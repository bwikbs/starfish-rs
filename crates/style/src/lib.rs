//! starfish-style — style resolution (M3).
//!
//! Given a [`Document`] and parsed author [`Stylesheet`]s, produce a
//! [`StyledTree`]: one typed [`ComputedStyle`] per element, after selector
//! matching, the cascade, and inheritance. See `docs/design/M3-style.md`.

pub mod anchor; // E227
pub use properties::side_of;
mod animate; // E139-M1
mod calc;
pub mod canvas; // E235-M3
mod cascade;
mod computed;
pub mod container;
mod counters;
mod custom; // E151-M6
pub mod registered; // E228-M1
mod gap_rules; // E214-M1
mod gradient; // E108-M9
mod grammar; // E113-M1
mod grid;
mod hints;
mod images; // E215-M7
mod interpolate;
mod kept;
pub mod clamp; // E218-M1
pub mod margin_trim; // E220-M1
mod stretch; // E221-M2
pub mod text_box; // E219-M1
pub mod text_lines; // E216-M2 // E200-M1
mod matching;
mod validity;
mod media;
mod properties;
mod restyle_mutation;
mod scoped; // E155 // E103-M2
mod memory; // E104-M2
mod rule_index; // E91-M4
mod highlight; // E101-M2
pub mod serialize; // E108-M3
pub mod shorthands; // E108-M3
mod supports;
pub use supports::supports_text;
mod space; // E148-M1
mod svg; // E137-M1
mod ua;

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use starfish_css::{KeyframesRule, Rule, Stylesheet};
use crate::container::Containers;
use starfish_dom::{Document, Interaction, SheetFile};

pub use calc::MathExpr;
pub use animate::{
    animates, apply_overrides, composite_of, compute, computed_text, css_frames, ease, sample,
    AnimationOverrides, Changed, Changes, Composite, Computed, End, Frame, OverrideEffect, Phase,
    Playing, StyleWatch, Target, Timing,
};
// E42-M3: custom `@counter-style` data, consumed by the layout marker formatter.
pub use counters::{format_counter, CounterStyleData, CounterStyleKind, CounterSystem};
pub use gap_rules::{GapRule, GapRules, RuleBreak, RuleList, RuleVisibility}; // E214-M1
pub use grid::{specified_grid, LineName, ListPart, NamedLine}; // E108-M7
pub use computed::{
    ContentSize, AlignItems, AlignSelf, AnimDirection, AnimFillMode, Animation, BackgroundLayer, BgAttachment,
    BgGeometryBox, Break,
    BgImage,
    BgRepeat, BgSize, BgSizeAxis, BlendMode, BorderCollapse, BorderImage, BorderImageRepeat,
    BorderImageSlice, BorderImageWidth,
    BorderStyle, BoxShadow, BoxSizing, VerticalAlign,
    CaptionSide, Clear, ClipGeometryBox, ShapeOutside, ClipRadius, ClipShape, ColumnFill, ColumnSpan, ColumnWrap, ComputedStyle, ConicGradient, ContainerType, Content, Corners,
    ContentVisibility, Direction, Display, Easing, EmphasisMark, EmphasisShape,
    FilterFn, FlexDirection, FlexWrap, Float, FontKerning, FontStyle, FontVariantCaps,
    FontVariantLigatures, FontVariantNumeric, FontWeight, GradientStop, GradientStopPos,
    AutoRepeatKind, GridAutoRepeat, GridLine, SubgridLines,
    FitTolerance, GridPlacement, Hyphens, LanesDirection, ImageRendering, IndividualTransform, Isolation, JumpTerm,
    JustifyContent, Length, LengthPct,
    LineHeight, LinearGradient, ListStylePosition, ListStyleType, MaskComposite,
    MaskMode, MaskSpec, MinMaxSize, ObjectFit, OffsetAnchor, OffsetPath, OffsetPathValue, OffsetRotate, Outline, Overflow, Overflows, OverflowWrap, PointerEvents, Position,
    RadialGradient, RadialSize, RubyPart,
    ScrollbarGutter, ScrollbarWidth, TabSize, TableLayout, TextAlign,
    TextDecorationLine, UnderlinePosition, DecorationBoxes, DecorationPaint, TextDecorationStyle, TextJustify, TextOrientation, TextOverflow, TextShadow,
    TextTransform, TextWrap,
    TrackSize, TransformFn, Transition, TransitionProp, UnicodeBidi, Visibility, WhiteSpace, WordBreak, LineBreak,
    TextSpacingTrim, // E140-M2
    FONT_SLANT, FONT_STRETCH, NO_BOLD, NO_OBLIQUE, NO_OPTICAL_SIZE, SIZE_ADJUST, SMALL_CAPS, // E149
    WritingMode, CURSOR_KEYWORDS, USER_SELECT_KEYWORDS, // E107-M5
};
pub use computed::RestyleDamage; // E103-M1
mod touch_action; // E177-M2
pub use touch_action::TouchAction;
pub use svg::SvgValue; // E137-M1
pub use space::sin_cos; // E148-M5
pub use space::{from_2d, matrix4, mul4, perspective4, to_2d, translate4}; // E148-M1
pub use space::{Mat4, Space, SpaceFn, TransformBox, IDENTITY4};
pub use computed::{REFLOW_FIELDS, REPAINT_FIELDS}; // E103-M2
pub use computed::{AS_STORED, DENSITY}; // E108-M9, E215-M6
pub use computed::{ShapeCmd, ShapeControl, ShapeFrom, ShapeKind}; // E138-M4
pub use restyle_mutation::{prepare_restyle, restyle_mutation}; // E103-M2
pub use matching::{language, matches, with_scope};
pub use memory::sheets_memory; // E104-M2
pub use highlight::{boxless_pseudo, with_highlights, Highlight, Highlights}; // E101-M2, E222-M2
pub use validity::{validity, will_validate, Validity}; // E58-M3
pub use properties::{clip_path_attribute, declaration_valid}; // E107-M7
pub use grammar::images_text; // E149-M4
pub use media::media_matches;
pub use starfish_css::{ColorScheme, Contrast, PointerKind, PseudoElement, Rgba};
pub use starfish_dom::NodeId;

use cascade::{
    cascade_pseudo, cascade_shared, foreign_rules, CascadeCache, ForeignRule, Origin,
};
use properties::EmContext;

/// E33-M3: one cascade scope's active rules — UA + author sheets pre-flattened
/// to their viewport-active rules, each tagged with origin + layer rank.
type ActiveSheets<'a> = Vec<(Origin, Vec<(&'a Rule, u32)>)>;

/// Layer rank for rules outside any `@layer` (E24-M2): unlayered styles beat
/// every layered style (for normal declarations), so they get the largest rank.
/// Layered rules rank by their layer's position in the order of all layers
/// (later-declared = larger = wins among normal declarations).
pub(crate) const UNLAYERED: u32 = u32::MAX;

/// The render viewport, in CSS px (E13-M3). Threaded into the cascade so
/// `@media` queries and `vw`/`vh`/`vmin`/`vmax` units can resolve against it.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Viewport {
    pub width: f32,
    pub height: f32,
    /// The size of the query containers, for the `cq*` units (E25-M1); E204-M3: `None`
    /// where there is no container for that axis.
    pub container_width: Option<f32>,
    pub container_height: Option<f32>,
    /// Whether the inline axis of what the units are on is the vertical one.
    // shortcut: that of its parent; pass its own when a page changes both on one element.
    pub container_vertical: bool,
    /// User-preference + interaction features for `@media` (E27-M2).
    pub prefs: MediaPrefs,
    /// E108-M4: of the font the value at hand is for.
    pub font: FontUnits,
    /// E218-M4: the `line-height` the element will have, where it does not yet, and what the
    /// units of the font of the root element are; `None`: the values at hand are for that.
    pub line: Option<LineHeight>,
    pub root: Option<RootUnits>,
}

/// E108-M4: the lengths a font gives, for a size of 1.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FontUnits {
    /// The advance of "0".
    pub ch: f32,
    /// The height of "x".
    pub ex: f32,
    /// E218-M4: the height of a capital letter, the advance of "水", and a line of
    /// `line-height: normal`.
    pub cap: f32,
    pub ic: f32,
    pub line: f32,
    /// What `lh` is, in px.
    pub lh: f32,
    pub root: RootUnits,
}

/// E218-M4: the units of the font of the root element, in px.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RootUnits {
    pub ch: f32,
    pub ex: f32,
    pub cap: f32,
    pub ic: f32,
    pub lh: f32,
}

impl RootUnits {
    pub(crate) fn of(u: FontUnits, size: f32, lh: f32) -> RootUnits {
        RootUnits { ch: u.ch * size, ex: u.ex * size, cap: u.cap * size, ic: u.ic * size, lh }
    }
}

impl Default for FontUnits {
    fn default() -> Self {
        let root = RootUnits { ch: 8.0, ex: 8.0, cap: 11.2, ic: 16.0, lh: 19.2 };
        FontUnits { ch: 0.5, ex: 0.5, cap: 0.7, ic: 1.0, line: 1.2, lh: 19.2, root }
    }
}

type FontMeasure = Rc<dyn Fn(&ComputedStyle) -> FontUnits>;

thread_local! {
    static FONT_MEASURE: std::cell::RefCell<Option<FontMeasure>> = const { std::cell::RefCell::new(None) };
}

/// E108-M4: what `ch` and `ex` are in the styles computed from now on (per
/// thread): `f` gives them for the font of a style.
pub fn set_font_units(f: FontMeasure) {
    FONT_MEASURE.set(Some(f));
}

pub(crate) fn font_units(style: &ComputedStyle) -> FontUnits {
    FONT_MEASURE.with_borrow(|f| f.as_ref().map(|f| f(style))).unwrap_or_default()
}

/// E218-M4: how high a line of `style` is: 1lh.
pub(crate) fn line_px(style: &ComputedStyle, line: LineHeight) -> f32 {
    match line {
        LineHeight::Normal => font_units(style).line * style.font_size,
        LineHeight::Number(n) => n * style.font_size,
        LineHeight::Px(p) => p,
    }
}

/// `vp` for what is in the document that the root element `html` is of.
pub(crate) fn in_root(vp: Viewport, html: Option<&Rc<ComputedStyle>>) -> Viewport {
    let of = |s: &Rc<ComputedStyle>| RootUnits::of(font_units(s), s.font_size, line_px(s, s.line_height));
    Viewport { root: html.map(of).or(vp.root), ..vp }
}

/// E117-M2: one `unit` in px for an element of style `style` (the root's
/// `root`), as a length attribute of SVG uses it; `None` for no length unit.
pub fn unit_px(
    style: &ComputedStyle,
    root: &ComputedStyle,
    vp: Viewport,
    unit: &str,
) -> Option<f32> {
    let lh = |s: &ComputedStyle| line_px(s, s.line_height);
    let (fs, rfs) = (style.font_size, root.font_size);
    let own = font_units(style);
    let of_root = RootUnits::of(font_units(root), rfs, lh(root));
    let vp = Viewport { font: FontUnits { lh: lh(style), root: of_root, ..own }, ..vp };
    Some(match unit.to_ascii_lowercase().as_str() {
        "" | "px" => 1.0,
        "em" => fs,
        "rem" => rfs,
        "vw" => vp.width / 100.0,
        "vh" => vp.height / 100.0,
        "vmin" => vp.width.min(vp.height) / 100.0,
        "vmax" => vp.width.max(vp.height) / 100.0,
        u => calc::extra_unit_px(u, fs, vp)?,
    })
}

/// The user-preference + interaction state `@media` queries read (E27-M2).
/// Defaults model a typical desktop: light scheme, no motion/contrast
/// preference, a fine pointer that can hover.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MediaPrefs {
    pub color_scheme: ColorScheme,
    pub reduced_motion: bool,
    pub contrast: Contrast,
    pub pointer: PointerKind,
    pub hover: bool,
    /// Device pixel ratio in dppx, for `resolution` queries (E27-M3).
    pub dpr: f32,
    /// E105-M3b: the height of the window the page is shown in; `None` (a
    /// page rendered whole, without a window): 3/4 of the width.
    pub height: Option<f32>,
}

impl Default for MediaPrefs {
    fn default() -> Self {
        MediaPrefs {
            color_scheme: ColorScheme::Light,
            reduced_motion: false,
            contrast: Contrast::NoPreference,
            pointer: PointerKind::Fine,
            hover: true,
            dpr: 1.0,
            height: None,
        }
    }
}

// E105-M3b
impl From<f32> for Viewport {
    fn from(width: f32) -> Viewport {
        Viewport::from_width(width)
    }
}

impl Viewport {
    /// E105-M3b: the viewport `width` wide that `prefs` describe.
    pub fn new(width: f32, prefs: MediaPrefs) -> Viewport {
        let mut vp = Viewport { prefs, ..Viewport::from_width(width) };
        if let Some(height) = prefs.height {
            vp.height = height;
        }
        vp
    }

    /// Build a viewport from a width, assuming a deterministic 4:3 aspect ratio
    /// (height = width × 0.75; 800 → 600). Layout sizes the page off the width;
    /// this gives `vh`/orientation a stable height without a real layout pass.
    pub fn from_width(width: f32) -> Viewport {
        Viewport {
            width,
            height: width * 0.75,
            container_width: None,
            container_height: None,
            container_vertical: false,
            prefs: MediaPrefs::default(),
            font: FontUnits::default(),
            line: None,
            root: None,
        }
    }

    /// E204-M3: px per one of a `cq*` unit.
    pub(crate) fn container_unit(self, unit: &str) -> Option<f32> {
        let (w, h) = (self.container_width.unwrap_or(self.width), self.container_height.unwrap_or(self.height));
        let (inline, block) = if self.container_vertical { (h, w) } else { (w, h) };
        let of = match unit {
            "cqw" => w,
            "cqh" => h,
            "cqi" => inline,
            "cqb" => block,
            "cqmin" => w.min(h),
            "cqmax" => w.max(h),
            _ => return None,
        };
        UNITS_USED.set(true);
        Some(of / 100.0)
    }
}

thread_local! {
    /// E204-M1: a `cq*` unit was read since this was reset.
    static UNITS_USED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Side table mapping each styled element to its computed style.
// E92-M4: `PartialEq` lets `Page::render` reuse a frame whose styles are unchanged.
#[derive(Debug, Default, Clone)]
pub struct StyledTree {
    // E96-M4: shared — elements whose cascade read the same inputs hold one
    // allocation (`cascade_shared`); sampling copies on write.
    styles: HashMap<NodeId, Rc<ComputedStyle>>,
    // E53-M3: the pseudo `(style, text)` entries are boxed. `cascade_pseudo`
    // returns a `Box` so its large by-value result occupies only an 8-byte slot in
    // the recursive `style_node`'s stack frame (one frame per nesting level); a
    // by-value `(ComputedStyle, String)` per pseudo × 5 pseudos inflated that frame
    // ~6.7 KB, overflowing the deeply-nested-table test's stack. Heap storage keeps
    // the frame small without copying on insert.
    /// Generated `::before` pseudo: element → (pseudo style, content text) (E7-M2).
    before: HashMap<NodeId, Box<(ComputedStyle, String)>>,
    /// Generated `::after` pseudo.
    after: HashMap<NodeId, Box<(ComputedStyle, String)>>,
    /// `::marker` pseudo: element → (pseudo style, content text) (E35-M1). The
    /// content string is empty when no `content` was specified (style-only rule).
    marker: HashMap<NodeId, Box<(ComputedStyle, String)>>,
    /// `::placeholder` pseudo: element → (pseudo style, content text) (E35-M2).
    /// Like `::marker`, the content string is empty for style-only rules.
    placeholder: HashMap<NodeId, Box<(ComputedStyle, String)>>,
    /// `::first-letter` pseudo: element → (pseudo style, content text) (E35-M3).
    /// Like `::marker`, the content string is empty (the styled letter comes from
    /// the block's first text run, split out in the box tree).
    first_letter: HashMap<NodeId, Box<(ComputedStyle, String)>>,
    /// E115-M3: the cascaded `::first-line` pseudo of an element (its host).
    first_line: HashMap<NodeId, Box<(ComputedStyle, String)>>,
    /// E115-M3: the style of an element's content on a first line
    /// (`derive_first_lines`): the host's `::first-line` for the host, and for
    /// the elements on its first line their style inheriting from it. What
    /// `pseudo(id, FirstLine)` returns.
    first_line_of: HashMap<NodeId, Box<(ComputedStyle, String)>>,
    /// E95-M2: an element's cascaded style from before `apply_animations` /
    /// `apply_transitions` sampled into it — what its children inherit from
    /// and `restyle_interaction` restarts from. Not part of `==`.
    unsampled: HashMap<NodeId, Rc<ComputedStyle>>,
    /// E103-M2: the elements with a pseudo-element whose `content` reads the
    /// counter / quote state (`CounterState::touched`): cascading one again
    /// alone cannot reproduce it. E154-M5: with the state before and after each of those.
    /// Not part of `==`.
    counted: HashMap<NodeId, Vec<(PseudoElement, Box<Counted>)>>,
    /// E154-M5: `Document::raised` of the styles. Not part of `==`.
    raised: HashSet<(NodeId, bool)>,
    /// E105-M3b: the viewport the styles are for, which layout uses as well.
    /// Not part of `==`: a change of it starts over anyway.
    viewport: Option<Viewport>,
    /// E154-M5: `Document::shadow_version` of the styles. Not part of `==`.
    shadow_version: u64,
    /// E234-M2: `Document::transition_version`, in the same way.
    transition_version: u64,
    /// E155-M1: the sheets of each shadow root. Not part of `==`.
    scopes: Rc<HashMap<NodeId, scoped::SheetList>>,
    /// E227-M4: the `@position-try` rules.
    try_rules: Rc<anchor::TryRules>,
    /// E139-M1: the CSS animations and transitions are not this tree's to
    /// sample: `apply_overrides` puts them in. Not part of `==`.
    scripted: bool,
    /// E139-M10: what `apply_overrides` put on it. Not part of `==`.
    sampling: Option<Box<animate::Sampling>>,
    /// E163-M3: what the sheets read, for `restyle_mutation`. Not part of `==`.
    reach: Option<Rc<restyle_mutation::KeptReach>>,
    /// E163-M6: what each of its `asks` said of an element. Not part of `==`.
    has_answers: HashMap<(usize, NodeId), bool>,
    /// E204-M1: the size of the content box of each query container, as the styles have
    /// it. Not part of `==`.
    containers: Containers,
    /// Whether they depend on containers (`@container`, `cq*`). Not part of `==`.
    queries: bool,
}

// E95-M2: equal when they render the same (`unsampled` aside).
impl PartialEq for StyledTree {
    fn eq(&self, other: &Self) -> bool {
        // E108-M3: most styles are the same allocation from frame to frame.
        let same = |(n, a): (&NodeId, &Rc<ComputedStyle>)| {
            other.styles.get(n).is_some_and(|b| Rc::ptr_eq(a, b) || a == b)
        };
        self.styles.len() == other.styles.len()
            && self.styles.iter().all(same)
            && self.before == other.before
            && self.after == other.after
            && self.marker == other.marker
            && self.placeholder == other.placeholder
            && self.first_letter == other.first_letter
            && self.first_line_of == other.first_line_of
    }
}

impl StyledTree {
    /// E204-M1: whether the styles may be others when the query containers are like `now`.
    pub fn asks_for(&self, now: &Containers) -> bool {
        self.queries && self.containers != *now
    }

    /// E204-M1: whether they depend on a query container.
    pub fn has_containers(&self) -> bool {
        self.queries && self.styles.values().any(|s| s.container_type != ContainerType::Normal || s.container_scroll || s.container_anchored)
    }

    /// E225-M1: whether they may depend on how something is scrolled.
    pub fn asks_scroll(&self) -> bool {
        self.queries && self.styles.values().any(|s| s.container_scroll || s.container_anchored)
    }

    /// What the styles take the query containers for.
    pub fn containers(&self) -> &Containers {
        &self.containers
    }

    /// Whether an element has a style that is `such`.
    // shortcut: pseudo-elements are not looked at; do it when one alone has vertical lines.
    pub fn has(&self, such: impl Fn(&ComputedStyle) -> bool) -> bool {
        self.styles.values().any(|s| such(s))
    }

    /// E227-M2: `None` where nothing asks for an anchor, else the elements that may be one
    /// without a name.
    pub fn anchors_wanted(&self, doc: &Document) -> Option<std::collections::HashSet<NodeId>> {
        let asks = ComputedStyle::asks_anchor;
        let own = self.styles.iter().filter(|e| asks(e.1)).map(|e| doc.implicit_anchor(*e.0));
        let pseudos = self.before.iter().chain(&self.after).filter(|e| asks(&e.1 .0)).map(|e| Some(*e.0));
        let mut all = own.chain(pseudos).peekable();
        all.peek()?;
        Some(all.flatten().collect())
    }

    /// E208-M2: the styles to lay out with where the root element takes the lines of the
    /// `<body>` for its own; `None` where they are the same.
    pub fn with_lines_of(&self, root: NodeId, body: NodeId) -> Option<StyledTree> {
        let (from, to) = (self.get(body)?, self.get(root)?);
        if (from.writing_mode, from.direction) == (to.writing_mode, to.direction) {
            return None;
        }
        let mut to = to.clone();
        (to.writing_mode, to.direction) = (from.writing_mode, from.direction);
        let mut tree = self.clone();
        tree.styles.insert(root, Rc::new(to));
        Some(tree)
    }

    /// E208-M2: the styles `map` gives those of what is in the elements that are `within`,
    /// and nothing else.
    pub fn map_styles(
        &self,
        doc: &Document,
        within: impl Fn(&ComputedStyle) -> bool,
        map: impl Fn(&ComputedStyle) -> ComputedStyle,
    ) -> StyledTree {
        let mut tree = StyledTree { viewport: self.viewport, ..Default::default() };
        // (Elements that share a style go on sharing it.)
        let mut seen: HashMap<*const ComputedStyle, Rc<ComputedStyle>> = HashMap::new();
        let mut stack: Vec<NodeId> = self.styles.iter().filter(|(_, s)| within(s)).map(|(&n, _)| n).collect();
        for side in PSEUDO_SIDES {
            for &n in self.styles.keys() {
                let Some((s, text)) = self.pseudo(n, side.clone()) else { continue };
                if within(s) {
                    stack.push(n);
                }
                let entry = Box::new((map(s), text.clone()));
                match side {
                    PseudoElement::FirstLine => tree.first_line_of.insert(n, entry),
                    _ => tree.pseudo_map(&side).insert(n, entry),
                };
            }
        }
        while let Some(n) = stack.pop() {
            if tree.styles.contains_key(&n) {
                continue;
            }
            if let Some(s) = self.styles.get(&n) {
                let to = seen.entry(Rc::as_ptr(s)).or_insert_with(|| Rc::new(map(s)));
                tree.styles.insert(n, to.clone());
            }
            stack.extend(doc.composed_children(n));
        }
        tree
    }

    /// E105-M3b: the viewport to lay the tree out in, `width` wide.
    pub fn viewport(&self, width: f32) -> Viewport {
        self.viewport.filter(|vp| vp.width == width).unwrap_or(Viewport::from_width(width))
    }

    /// E103-M1: the elements whose style differs from `old` (the tree of an
    /// earlier frame of the same document), each with its damage — an
    /// element that is new, or whose `::before` / `::after` / `::marker` /
    /// `::placeholder` / `::first-letter` entry changed, is a `Rebuild`.
    /// Elements only `old` has are not listed (their nodes left the tree).
    pub fn damage_since(&self, old: &StyledTree) -> Vec<(NodeId, RestyleDamage)> {
        let _once = custom::CompareOnce::new();
        let mut out = Vec::new();
        // Elements share style allocations (E96-M4): each (old, new) pair of
        // allocations is compared once.
        let mut seen: HashMap<(*const ComputedStyle, *const ComputedStyle), RestyleDamage> =
            HashMap::new();
        for (&id, style) in &self.styles {
            // E103-M6: a pseudo-element entry with the same text is damaged
            // as its style is; one that comes, goes or changes its text is
            // other boxes.
            let pseudos = PSEUDO_SIDES
                .into_iter()
                .map(|side| pseudo_damage(old.pseudo(id, side.clone()), self.pseudo(id, side)))
                .max()
                .unwrap_or_default();
            let damage = match old.styles.get(&id) {
                None => RestyleDamage::Rebuild,
                Some(was) if Rc::ptr_eq(was, style) => RestyleDamage::None,
                Some(was) => *seen
                    .entry((Rc::as_ptr(was), Rc::as_ptr(style)))
                    .or_insert_with(|| style.damage(was)),
            };
            let damage = damage.max(pseudos);
            if damage != RestyleDamage::None {
                out.push((id, damage));
            }
        }
        out.sort_by_key(|d| d.0.index());
        out
    }

    /// Computed style for a node. Panics if `id` was not styled (a bug — every
    /// element is inserted during the walk).
    pub fn computed(&self, id: NodeId) -> &ComputedStyle {
        &self.styles[&id]
    }

    /// Non-panicking lookup (None for Document/Doctype/Comment/Text nodes).
    pub fn get(&self, id: NodeId) -> Option<&ComputedStyle> {
        self.styles.get(&id).map(|s| &**s)
    }

    /// The computed style + content text for `id`'s `::before`/`::after` pseudo,
    /// if one was generated (E7-M2).
    pub fn pseudo(&self, id: NodeId, side: PseudoElement) -> Option<&(ComputedStyle, String)> {
        // E53-M3: entries are boxed; deref to the public `&(ComputedStyle, String)`.
        let boxed = match side {
            PseudoElement::Before => self.before.get(&id),
            PseudoElement::After => self.after.get(&id),
            // E35-M1: `::marker` pseudo style for a list item.
            PseudoElement::Marker => self.marker.get(&id),
            // E35-M2: `::placeholder` pseudo style for a form control.
            PseudoElement::Placeholder => self.placeholder.get(&id),
            // E35-M3: `::first-letter` pseudo style for a block's first letter.
            PseudoElement::FirstLetter => self.first_letter.get(&id),
            // E115-M3: the content's style on the first line.
            PseudoElement::FirstLine => self.first_line_of.get(&id),
            // E33-M3: `::slotted` is not a generated-content pseudo.
            // E101-M2: nor is `::selection`.
            PseudoElement::Slotted(..) | PseudoElement::Part(..) | PseudoElement::Selection | PseudoElement::Highlight(_) | PseudoElement::Transition(_) | PseudoElement::Unshown => None,
        };
        boxed.map(|b| &**b)
    }

    /// E115-M3: the cascaded entry of pseudo-element `side` of `id` — for
    /// `::first-line` its host's own, not the derived `first_line_of`.
    fn cascaded(&self, id: NodeId, side: PseudoElement) -> Option<&(ComputedStyle, String)> {
        match side {
            PseudoElement::FirstLine => self.first_line.get(&id).map(|b| &**b),
            side => self.pseudo(id, side),
        }
    }

    /// E115-M3: fill `first_line_of` from the `::first-line` hosts: the host
    /// gets its pseudo; an element on the host's first line — an inline, or
    /// the first in-flow block with nothing before it, down from the host —
    /// is cascaded again with its parent's first-line style as the parent.
    /// E115-M5: with `changed` (a restyle), only for the hosts with a changed
    /// element around or in them.
    // shortcut: without container queries, `@scope` or shadow-tree rules, and
    // unsampled by animations; pass them in when a page needs them.
    fn derive_first_lines(
        &mut self,
        doc: &Document,
        sheets: &ActiveSheets,
        cache: &mut CascadeCache,
        vp: Viewport,
        counter_styles: &HashMap<String, CounterStyleData>,
        changed: Option<&HashSet<NodeId>>,
    ) {
        let up = |n: NodeId| std::iter::successors(Some(n), |&n| doc.flat_parent(n));
        let mut hosts: Vec<NodeId> = self.first_line.keys().copied().collect();
        match changed {
            None => self.first_line_of.clear(),
            Some(changed) => {
                let around: HashSet<NodeId> = changed.iter().flat_map(|&n| up(n)).collect();
                let affected =
                    |h: NodeId| around.contains(&h) || up(h).any(|n| changed.contains(&n));
                hosts.retain(|&h| affected(h));
                // An entry goes with its host (the nearest one up): when
                // that is affected or is no host any more.
                let first_line = &self.first_line;
                self.first_line_of.retain(|&n, _| {
                    up(n)
                        .find(|a| first_line.contains_key(a))
                        .is_some_and(|h| !affected(h))
                });
            }
        }
        hosts.sort_by_key(|n| n.index());
        // E155-M1: in a shadow tree, by the rules of that tree.
        let ua = ua::ua_stylesheet(doc.mode() == starfish_dom::DocumentMode::Quirks);
        let owned: Vec<(NodeId, scoped::SheetList)> = match doc.has_shadow_trees() && !hosts.is_empty() {
            true => scoped::within(doc, &hosts.iter().copied().collect())
                .into_iter()
                .map(|sr| (sr, scoped::sheets_of(doc, sr)))
                .collect(),
            false => Vec::new(),
        };
        let scoped = scoped::Scoped::new(&ua, &owned, vp, sheets);
        let mut scoped_caches = scoped.caches();
        for host in hosts {
            // Only block containers have a first line (not flex, grid or
            // table containers).
            let block = |d: Display| {
                matches!(
                    d,
                    Display::Block | Display::InlineBlock | Display::FlowRoot | Display::TableCell | Display::TableCaption
                )
            };
            if !self.styles.get(&host).is_some_and(|s| block(s.display)) {
                continue;
            }
            let fl = self.first_line[&host].0.clone();
            self.first_line_of.insert(host, Box::new((fl.clone(), String::new())));
            let root = doc.children(doc.root()).into_iter().find_map(|n| self.styles.get(&n));
            let root_font_size = root.map_or(16.0, |s| s.font_size);
            let vp = in_root(vp, root);
            let mut stack = vec![(host, Rc::new(fl))];
            while let Some((x, x_fl)) = stack.pop() {
                let mut before = false; // in-flow content before this child
                for c in doc.composed_children(x) {
                    let Some(cs) = self.styles.get(&c).cloned() else {
                        let text = |t: &str| !t.trim_ascii().is_empty();
                        before |= matches!(doc.kind(c), starfish_dom::NodeKind::Text(t) if text(t));
                        continue;
                    };
                    let in_flow = cs.float == Float::None
                        && !matches!(cs.position, Position::Absolute | Position::Fixed)
                        && cs.display != Display::None;
                    let inline = in_flow && matches!(cs.display, Display::Inline | Display::Contents);
                    let first_block = !before && in_flow && cs.display == Display::Block;
                    before |= in_flow;
                    if !(inline || first_block) || self.first_line.contains_key(&c) {
                        continue;
                    }
                    let ctx = EmContext {
                        parent_font_size: x_fl.font_size,
                        root_font_size,
                        viewport: vp,
                        counter_styles,
                    };
                    let none = None;
                    let own = doc.enclosing_shadow_root(c).and_then(|sr| scoped.at(sr));
                    let (sheets, cache) = match own {
                        Some(i) => (&scoped.lists[i], &mut scoped_caches[i]),
                        None => (sheets, &mut *cache),
                    };
                    let foreign = foreign_rules(doc, c, None, &scoped, None);
                    let v = cascade_shared(doc, c, sheets, ctx, &x_fl, cache, none, &foreign);
                    self.first_line_of.insert(c, Box::new(((*v).clone(), String::new())));
                    stack.push((c, v));
                }
            }
        }
    }

    /// E229-M3: whether a shadow tree has `@keyframes`.
    pub fn has_shadow_keyframes(&self) -> bool {
        self.scopes.values().any(|list| list.iter().any(|s| !s.keyframes.is_empty()))
    }

    /// E139-M1: the entry of a pseudo-element that can be animated.
    fn pseudo_mut(
        &mut self,
        id: NodeId,
        side: &PseudoElement,
    ) -> Option<&mut (ComputedStyle, String)> {
        let own = [PseudoElement::Before, PseudoElement::After, PseudoElement::Marker];
        let map = own.contains(side).then(|| self.pseudo_map(side))?;
        map.get_mut(&id).map(|e| &mut **e)
    }

    /// The table of the cascaded pseudo-elements at `side`.
    fn pseudo_map(
        &mut self,
        side: &PseudoElement,
    ) -> &mut HashMap<NodeId, Box<(ComputedStyle, String)>> {
        match side {
            PseudoElement::Before => &mut self.before,
            PseudoElement::Marker => &mut self.marker,
            PseudoElement::Placeholder => &mut self.placeholder,
            PseudoElement::FirstLetter => &mut self.first_letter,
            PseudoElement::FirstLine => &mut self.first_line,
            _ => &mut self.after,
        }
    }

    /// The pseudo style alone (for paint/layout style resolution via BoxStyleRef).
    pub fn pseudo_style(&self, id: NodeId, side: PseudoElement) -> Option<&ComputedStyle> {
        self.pseudo(id, side).map(|(s, _)| s)
    }

    /// True if any styled element declares a CSS transition (E17-M3). Gates the
    /// transition sampling pass so non-transition pages skip the second cascade.
    pub fn has_transitions(&self) -> bool {
        // E59-M3: a transition declared on a `::before`/`::after` pseudo also
        // requires the sampling pass.
        self.styles.values().any(|s| !s.transitions.is_empty())
            || self
                .before
                .values()
                .chain(self.after.values())
                .any(|e| !e.0.transitions.is_empty())
    }

    /// E226-M2: the elements with a `scroll-snap-type`.
    pub fn snappers(&self) -> Vec<NodeId> {
        let kind = |s: &ComputedStyle| s.scroll_snap.as_ref().is_some_and(|s| s.snap_type.as_deref().is_some_and(|t| t != "none"));
        let mut all: Vec<_> = self.styles.iter().filter(|(_, s)| kind(s)).map(|(n, _)| *n).collect();
        all.sort_unstable_by_key(|n| n.index());
        all
    }

    /// E146-M3: whether scrolling may move a box: one is `fixed` or `sticky`.
    pub fn has_pinned(&self) -> bool {
        let pseudos = self.before.values().chain(self.after.values()).map(|e| &e.0);
        let mut all = self.styles.values().map(|s| &**s).chain(pseudos);
        all.any(|s| matches!(s.position, Position::Fixed | Position::Sticky))
    }

    /// E95-M2: no element or `::before` / `::after` declares an animation or
    /// a transition, so sampling them (at any time) leaves the tree as it is.
    /// E100-M4: nor did `apply_overrides` sample a script / SMIL effect into
    /// it (it records the element in `unsampled`, as the other passes do).
    /// E139-M1: where scripts have the animations, those effects are all.
    pub fn is_static(&self) -> bool {
        if self.scripted {
            return self.unsampled.is_empty();
        }
        let pseudos = self
            .before
            .values()
            .chain(self.after.values())
            .map(|e| &e.0);
        !self.has_transitions()
            && self.unsampled.is_empty() // E100-M4
            && self
                .styles
                .values()
                .map(|s| &**s)
                .chain(pseudos)
                .all(|s| s.animation.is_empty())
    }
}

/// Build the styled tree at the default 800×600 viewport. Back-compat shim
/// (E13-M3): every existing caller stays unchanged; only `render_document`
/// threads the real viewport via `style_tree_vp`.
pub fn style_tree(doc: &Document, author_sheets: &[Stylesheet]) -> StyledTree {
    style_tree_vp(doc, author_sheets, Viewport::from_width(800.0))
}

/// Build the styled tree against a given [`Viewport`] (E13-M3). Walks the DOM
/// from the root, cascading each element against the UA sheet + the given author
/// stylesheets (their @media-active rules flattened in true source order),
/// applying inheritance. Infallible.
pub fn style_tree_vp(doc: &Document, author_sheets: &[Stylesheet], vp: Viewport) -> StyledTree {
    style_tree_containers(doc, author_sheets, vp, HashMap::new())
}

/// [`style_tree_vp`], where the query containers are like this (E25-M1).
pub fn style_tree_containers(
    doc: &Document,
    author_sheets: &[Stylesheet],
    vp: Viewport,
    containers: impl Into<Containers>,
) -> StyledTree {
    let containers = containers.into();
    UNITS_USED.set(false);
    // E90-M5: a quirks-mode document gets the quirks UA rules too.
    let ua = ua::ua_stylesheet(doc.mode() == starfish_dom::DocumentMode::Quirks);
    // Precedence-base order: UA first, then author sheets in given order. Each
    // sheet is pre-flattened to its viewport-active rules (top-level rules with
    // matching @media blocks interleaved at their source_index) ONCE here, so
    // every per-element cascade and the match cache see the same rule sequence.
    let active = active_sheets(&ua, author_sheets, vp);

    // E11-M2: memoize per-element selector matches across the whole walk.
    let mut cache = CascadeCache::new(&active, sheet_ids(doc, author_sheets));

    // E33-M3: per-shadow-root scoped stylesheets. For each host with a shadow
    // root, parse every `<style>` element's text within that root's subtree
    // (plain-children DFS — nested shadow roots aren't in the child chain, so
    // they form separate scopes automatically). Owned here for the whole fn.
    let shadow_owned: Vec<(NodeId, scoped::SheetList)> = doc
        .shadow_hosts()
        .into_iter()
        .filter_map(|host| doc.shadow_root(host))
        .map(|sr| (sr, scoped::sheets_of(doc, sr)))
        .collect();

    // sr → its active rules (UA + the scoped sheets). Document author sheets are
    // intentionally excluded (encapsulation).
    let scoped_active = scoped::Scoped::new(&ua, &shadow_owned, vp, &active);
    let mut scoped_caches = scoped_active.caches();

    let shadow_version = doc.shadow_version();
    let raised = doc.raised();
    let scopes: HashMap<_, _> = shadow_owned.iter().cloned().collect();
    let scopes = Rc::new(scopes);
    let transition_version = doc.transition_version();
    let mut tree = StyledTree { viewport: Some(vp), shadow_version, transition_version, raised, scopes, containers, ..StyledTree::default() };
    tree.styles.reserve(doc.node_count() as usize); // E94-M5: no rehash while styling
    let parent_initial = Rc::new(root_parent_style(doc, author_sheets, &tree.scopes, vp));
    let counter_styles = counter_style_map(author_sheets);
    tree.try_rules = Rc::new(anchor::try_rules(author_sheets, &tree.scopes, vp));
    let root_font_size = parent_initial.font_size;

    // E16-M1: live counter stack, threaded through the pre-order walk.
    let mut counters = counters::CounterState::default();

    // E33-M3: bundle the shadow scopes (empty maps on the non-shadow path).
    let mut scopes = Scopes {
        scoped_active: &scoped_active,
        scoped_caches: &mut scoped_caches,
    };

    // Pre-order DFS from the document root over element subtrees.
    let mut root_fs = root_font_size;
    for child in doc.children(doc.root()) {
        style_node(
            doc,
            child,
            &parent_initial,
            &active,
            vp,
            &mut root_fs,
            &mut tree,
            &mut cache,
            &mut scopes,
            &mut counters,
            None,
            &counter_styles,
        );
    }
    tree.derive_first_lines(doc, &active, &mut cache, vp, &counter_styles, None); // E115-M3
    let mut rules = active.iter().chain(scoped_active.lists.iter().flatten()).flat_map(|l| &l.1);
    tree.queries = rules.any(|r| r.0.queries.is_some() || highlight::asks_size(r.0)) || UNITS_USED.get();
    tree
}

/// E108-M3: the sheets `doc` is styled with, for `CascadeCache::new`.
fn sheet_ids(doc: &Document, author_sheets: &[Stylesheet]) -> Vec<starfish_css::SheetId> {
    let ua = ua::ua_stylesheet(doc.mode() == starfish_dom::DocumentMode::Quirks);
    std::iter::once(ua.id).chain(author_sheets.iter().map(|s| s.id)).collect()
}

/// E103-M5: an element `restyle_interaction` changed: its style from before
/// and the pseudo-element entries of it that changed, as they were.
#[derive(Debug, Clone)]
pub struct Restyled {
    pub node: NodeId,
    pub style: Rc<ComputedStyle>,
    pub pseudos: Vec<(PseudoElement, Option<Box<(ComputedStyle, String)>>)>,
}

/// E95-M2: update `tree` — `style_tree_vp(doc, author_sheets, vp)` from when
/// `doc`'s interaction state was `old`, then (as `Page` renders) sampled by
/// `apply_animations` and `apply_transitions` (from `from_tree`, when it has
/// any) at `at_seconds` (`None`: it is not) — to `doc`'s current state, cascading
/// again only what the change can reach: the elements entering or leaving a
/// state the sheets use, the subtrees reached by a rule using that state in a
/// non-subject compound (descendants, or later siblings' subtrees), and the
/// subtrees under a style that changed. Returns whether any element or
/// pseudo-element style changed; `None` (tree untouched) where that reach is
/// not worked out, so the caller restyles in full.
pub fn restyle_interaction(
    doc: &Document,
    author_sheets: &[Stylesheet],
    vp: Viewport,
    tree: &mut StyledTree,
    old: Interaction,
    at_seconds: Option<f32>,
    from_tree: Option<&StyledTree>,
) -> Option<Vec<Restyled>> {
    // E103-M5: was `Option<bool>` (any change) — now the changed elements
    // with what they were; empty = no style changed.
    use matching::{ACTIVE, FOCUS, FOCUS_WITHIN, HOVER, TARGET};
    if doc.has_shadow_trees() && starfish_css::host_context_seen() {
        return None; // E229-M2
    }
    let ua = ua::ua_stylesheet(doc.mode() == starfish_dom::DocumentMode::Quirks);
    let now = doc.interaction();
    let nodes = [old.hover, old.active, old.focus, old.target, now.hover, now.active, now.focus, now.target];
    UNITS_USED.set(false);
    if tree.shadow_version != doc.shadow_version() || tree.transition_version != doc.transition_version() {
        return None;
    }
    let active = active_sheets(&ua, author_sheets, vp);
    // E155-M1: in a shadow tree, or in what its slots show, the rules of that tree count.
    let owned: Vec<(NodeId, scoped::SheetList)> = match doc.has_shadow_trees() {
        true => scoped::around(doc, nodes.into_iter().flatten())
            .into_iter()
            .map(|sr| (sr, scoped::sheets_of(doc, sr)))
            .collect(),
        false => Vec::new(),
    };
    let scoped = scoped::Scoped::new(&ua, &owned, vp, &active);
    let (mut reach, mut used) = (Vec::new(), 0);
    for (_, rules) in active.iter().chain(scoped.lists.iter().flat_map(|l| &l[1..])) {
        for (rule, _) in rules {
            let mut states = 0;
            // shortcut: a scope that begins or ends at `:hover` styles in full; mark what
            // is in it when a page has one.
            let scopes = std::iter::successors(rule.scope.as_deref(), |s| s.outer.as_deref());
            if scopes.flat_map(|s| s.roots.iter().flatten().chain(&s.limits)).any(matching::uses_state) {
                return None;
            }
            for sel in &rule.selectors {
                states |= matching::state_reach(sel, &mut reach).ok()?;
            }
            // A state-dependent counter / quote in `content` shifts later ones.
            if states != 0
                && rule
                    .declarations
                    .iter()
                    .any(|d| {
                        d.name == "content" && cascade::content_uses_counters(d)
                            // E105-M5: an element's own are compared below.
                            || d.name.starts_with("counter-")
                                && rule.selectors.iter().any(|s| s.pseudo_element().is_some())
                    })
            {
                return None;
            }
            used |= states;
        }
    }

    // The elements entering or leaving each state some rule uses.
    let is_el = |n: &NodeId| doc.tag_name(*n).is_some();
    let chain = |n: Option<NodeId>| -> Vec<NodeId> {
        std::iter::successors(n, |&c| doc.parent(c))
            .filter(is_el)
            .collect()
    };
    let one = |n: Option<NodeId>| -> Vec<NodeId> { n.into_iter().filter(is_el).collect() };
    // E194-M3: and the hosts of the shadow trees it is in.
    let focused = |n: Option<NodeId>| -> Vec<NodeId> {
        let host = |n: &NodeId| doc.enclosing_shadow_root(*n).and_then(|r| doc.parent(r));
        std::iter::successors(n, host).filter(is_el).collect()
    };
    let shown = old.focus == now.focus && old.by_pointer != now.by_pointer;
    let mut flips: Vec<(u8, NodeId)> = Vec::new();
    for (state, a, b) in [
        (HOVER, chain(old.hover), chain(now.hover)),
        (ACTIVE, chain(old.active), chain(now.active)),
        (FOCUS_WITHIN, chain(old.focus), chain(now.focus)),
        // (`:focus-visible` may change where the focus is.)
        (FOCUS, focused(old.focus.filter(|_| !shown)), focused(now.focus)),
        (TARGET, one(old.target), one(now.target)),
    ] {
        if used & state != 0 {
            let (only_a, only_b) = (
                a.iter().filter(|n| !b.contains(n)),
                b.iter().filter(|n| !a.contains(n)),
            );
            flips.extend(only_a.chain(only_b).map(|&n| (state, n)));
        }
    }
    let dirty: HashSet<NodeId> = flips.iter().map(|f| f.1).collect();
    let mut forced: HashSet<NodeId> = HashSet::new();
    for &(state, e) in &flips {
        for r in reach.iter().filter(|r| r.states & state != 0) {
            if !matching::compound_matches(doc, e, &r.filter, None) {
                continue;
            }
            if r.siblings {
                let next = |&s: &NodeId| doc.next_element_sibling(s);
                forced.extend(std::iter::successors(doc.next_element_sibling(e), next));
            } else {
                let shadow = doc.shadow_root(e).map(|sr| doc.children(sr)).unwrap_or_default();
                forced.extend(doc.children(e).into_iter().chain(shadow).filter(is_el));
            }
        }
    }
    // E103-M2: the walk is shared with `restyle_mutation`.
    let run = restyle_marked(
        doc, author_sheets, &active, vp, tree, dirty, forced, at_seconds, from_tree,
        Default::default(),
    );
    let run = run.filter(|_| tree.queries || !UNITS_USED.get()); // E204-M1
    run.map(|r| r.1) // E103-M5: the changed elements
}

/// E95-M2 / E103-M2: cascade the `dirty` elements and the subtrees under the
/// `forced` ones (and under every style that changed) again and put the
/// results in `tree`. Returns whether a sampled style changed and the damage
/// of each element whose did (as `StyledTree::damage_since` lists it);
/// `None` (tree untouched) when the walk cannot tell.
#[allow(clippy::too_many_arguments)]
fn restyle_marked(
    doc: &Document,
    author_sheets: &[Stylesheet],
    active: &ActiveSheets,
    vp: Viewport,
    tree: &mut StyledTree,
    dirty: HashSet<NodeId>,
    forced: HashSet<NodeId>,
    at_seconds: Option<f32>,
    from_tree: Option<&StyledTree>,
    animated: cascade::Animated,
) -> Option<(bool, Vec<Restyled>, Vec<(NodeId, RestyleDamage)>)> {
    let mut marks: HashSet<NodeId> = HashSet::new();
    let mut below: HashMap<NodeId, Vec<NodeId>> = HashMap::new(); // E139-M10
    for &n in dirty.iter().chain(&forced) {
        let mut cur = Some(n);
        while let Some(c) = cur.filter(|&c| marks.insert(c)) {
            cur = doc.flat_parent(c); // E155-M1: what is not shown is not reached
            if let Some(p) = cur {
                below.entry(p).or_default().push(c);
            }
        }
    }

    let counter_styles = counter_style_map(author_sheets);
    // `apply_animations`' root font size: the root element's, unsampled.
    let html = doc
        .children(doc.root())
        .into_iter()
        .find(|&n| doc.tag_name(n) == Some("html"));
    let anim_rfs = html
        .and_then(|h| tree.unsampled.get(&h).or(tree.styles.get(&h)))
        .map_or_else(|| ComputedStyle::initial().font_size, |s| s.font_size);
    let mut cache = CascadeCache::new(active, sheet_ids(doc, author_sheets));
    cache.animated = animated; // E139-M5
    // E155-M1: the rules of the shadow trees the walk may come to.
    let ua = ua::ua_stylesheet(doc.mode() == starfish_dom::DocumentMode::Quirks);
    let owned: Vec<(NodeId, scoped::SheetList)> = match doc.has_shadow_trees() {
        true => scoped::within(doc, &dirty.union(&forced).copied().collect())
            .into_iter()
            .map(|sr| (sr, scoped::sheets_of(doc, sr)))
            .collect(),
        false => Vec::new(),
    };
    let scoped = scoped::Scoped::new(&ua, &owned, vp, active);
    let mut walk = Restyle {
        doc,
        sheets: active,
        vp,
        tree,
        keyframes: Keyframes { doc, page: keyframes_by_name(author_sheets), scopes: &tree.scopes },
        at_seconds,
        anim_rfs,
        from_tree,
        cache,
        scoped: &scoped,
        scoped_caches: scoped.caches(),
        counter_styles: &counter_styles,
        dirty,
        forced,
        marks,
        below,
        out: Vec::new(),
        changed: false,
    };
    let parent = Rc::new(root_parent_style(doc, author_sheets, &tree.scopes, vp));
    for child in doc.children(doc.root()) {
        walk.node(child, &parent, parent.font_size, false).ok()?;
    }
    let (out, any, mut cache) = (walk.out, walk.changed, walk.cache);
    let walk_marks = (walk.dirty, walk.forced);
    let mut changed = Vec::new(); // E103-M5
    let mut damage = Vec::new(); // E103-M2
    // E115-M5 (E155-M1: what is on a first line also depends on what is before it).
    let mut restyled_nodes = &walk_marks.0 | &walk_marks.1;
    restyled_nodes.extend(out.iter().map(|o| o.0));
    for (node, style, unsampled, pseudos) in out {
        // E103-M6: as `StyledTree::damage_since` — see `pseudo_damage`.
        let pseudo = PSEUDO_SIDES
            .into_iter()
            .zip(&pseudos)
            .filter(|(side, _)| *side != PseudoElement::FirstLine) // below
            .map(|(side, p)| pseudo_damage(tree.cascaded(node, side), p.as_deref()))
            .max()
            .unwrap_or_default();
        let d = match tree.styles.get(&node) {
            Some(was) => style.damage(was).max(pseudo),
            None => RestyleDamage::Rebuild,
        };
        if d != RestyleDamage::None {
            damage.push((node, d));
        }
        let differs = tree.styles.get(&node).is_some_and(|old| **old != *style);
        let old = tree.styles.insert(node, style);
        let mut was = Vec::new(); // E103-M5
        match unsampled {
            Some(u) => tree.unsampled.insert(node, u),
            None => tree.unsampled.remove(&node),
        };
        for (side, p) in PSEUDO_SIDES.into_iter().zip(pseudos) {
            let map = tree.pseudo_map(&side);
            let old = match p {
                Some(p) => map.insert(node, p),
                None => map.remove(&node),
            };
            if old.as_deref() != map.get(&node).map(|e| &**e) {
                was.push((side, old));
            }
        }
        if let Some(style) = old.filter(|_| differs || !was.is_empty()) {
            changed.push(Restyled { node, style, pseudos: was });
        }
    }
    // E155-M1: which elements are on a first line is part of the damage.
    let first = tree.first_line_of.clone();
    // E115-M3, E115-M5: only around what was restyled.
    tree.derive_first_lines(
        doc,
        active,
        &mut cache,
        vp,
        &counter_styles,
        Some(&restyled_nodes),
    );
    let lines = first.keys().chain(tree.first_line_of.keys().filter(|n| !first.contains_key(n)));
    for &n in lines {
        let d = pseudo_damage(first.get(&n).map(|e| &**e), tree.first_line_of.get(&n).map(|e| &**e));
        if d != RestyleDamage::None {
            match damage.iter_mut().find(|e| e.0 == n) {
                Some(e) => e.1 = e.1.max(d),
                None => damage.push((n, d)),
            }
        }
    }
    damage.sort_by_key(|d| d.0.index());
    Some((any, changed, damage))
}

/// E103-M6: the damage of a pseudo-element entry (style, content text)
/// going from `old` to `new`.
fn pseudo_damage(
    old: Option<&(ComputedStyle, String)>,
    new: Option<&(ComputedStyle, String)>,
) -> RestyleDamage {
    match (old, new) {
        (None, None) => RestyleDamage::None,
        (Some(old), Some(new)) if old.1 == new.1 => new.0.damage(&old.0),
        _ => RestyleDamage::Rebuild,
    }
}

/// E154-M5: the counters before and after a pseudo-element.
type Counted = (counters::CounterState, counters::CounterState);

/// E95-M2: the pseudo-elements `style_node` cascades per element.
const PSEUDO_SIDES: [PseudoElement; 6] = [
    PseudoElement::Before,
    PseudoElement::Marker,
    PseudoElement::Placeholder,
    PseudoElement::FirstLetter,
    PseudoElement::FirstLine, // E115-M3
    PseudoElement::After,
];

type PseudoEntry = Option<Box<(ComputedStyle, String)>>;

/// E95-M2: `restyle_interaction`'s walk down to the elements it cascades.
struct Restyle<'a> {
    doc: &'a Document,
    sheets: &'a ActiveSheets<'a>,
    vp: Viewport,
    tree: &'a StyledTree,
    keyframes: Keyframes<'a>,
    at_seconds: Option<f32>,
    anim_rfs: f32,
    from_tree: Option<&'a StyledTree>,
    cache: CascadeCache,
    /// E155-M1: of the shadow trees.
    scoped: &'a scoped::Scoped<'a>,
    scoped_caches: Vec<CascadeCache>,
    counter_styles: &'a HashMap<String, CounterStyleData>,
    /// Elements entering / leaving a state.
    dirty: HashSet<NodeId>,
    /// Roots of subtrees a state reaches (every element in them is cascaded).
    forced: HashSet<NodeId>,
    /// The above and their ancestors: where the walk goes.
    marks: HashSet<NodeId>,
    /// E139-M10: the marked children of each marked node (in no order).
    below: HashMap<NodeId, Vec<NodeId>>,
    /// Cascaded elements whose styles changed: (sampled) style, unsampled
    /// style when sampling applies, pseudo-element entries.
    out: Vec<(
        NodeId,
        Rc<ComputedStyle>,
        Option<Rc<ComputedStyle>>,
        Vec<PseudoEntry>,
    )>,
    /// Some sampled element or pseudo-element style changed.
    changed: bool,
}

impl Restyle<'_> {
    /// Visit `node` (child of an element styled `parent`, `rfs` the root
    /// font size), cascading it when `forced` (inside a reached subtree or
    /// under a changed style) or dirty. `Err` → the caller restyles in full.
    fn node(
        &mut self,
        node: NodeId,
        parent: &Rc<ComputedStyle>,
        rfs: f32,
        forced: bool,
    ) -> Result<(), ()> {
        let doc = self.doc;
        let Some(tag) = doc.tag_name(node) else {
            return Ok(());
        };
        let forced = forced || self.forced.contains(&node);
        if !forced && !self.marks.contains(&node) {
            return Ok(());
        }
        let tree = self.tree;
        // E103-M2: an element new to the tree has no style yet (it is
        // cascaded: its parent's children are forced).
        let old = tree.styles.get(&node);
        let old_raw = tree.unsampled.get(&node).or(old);
        // shortcut: `rem` follows the `<html>` ancestors only (as `style_node`
        // does for the root element); an `<html>` elsewhere in the tree would
        // need the pre-order value — track it if such documents show up.
        if !forced && !self.dirty.contains(&node) {
            let old_raw = old_raw.ok_or(())?;
            let rfs = if tag == "html" {
                self.vp = in_root(self.vp, Some(old_raw));
                old_raw.font_size
            } else {
                rfs
            };
            for child in self.below.remove(&node).unwrap_or_default() {
                self.node(child, old_raw, rfs, false)?;
            }
            return Ok(());
        }
        // E155-M1: by the rules of its own tree, as in `style_node`.
        // shortcut: not what is animated there; add its declarations to that tree's
        // cache when a page of web components animates.
        let near = doc.near_shadow(node);
        if near && !(self.cache.animated.is_empty() && self.scoped.covers(doc, node)) {
            return Err(());
        }
        let own = near.then(|| doc.enclosing_shadow_root(node)).flatten();
        let own = own.and_then(|sr| self.scoped.at(sr));
        let (sheets, cache) = match own {
            Some(i) => (&self.scoped.lists[i], &mut self.scoped_caches[i]),
            None => (self.sheets, &mut self.cache),
        };
        let around = container::Around { doc, tree, from: doc.flat_parent(node), rem: rfs, vp: self.vp };
        let ctx = EmContext {
            parent_font_size: parent.font_size,
            root_font_size: rfs,
            viewport: around.viewport(),
            counter_styles: self.counter_styles,
        };
        cache.props = old_raw.map(|s| s.custom_props.clone()); // E154-M5
        let style = element_style(
            doc,
            node,
            parent,
            sheets,
            ctx,
            cache,
            Some(around),
            &foreign_rules(doc, node, None, self.scoped, Some(around)),
        );
        let (index, anc) = (cache.index.clone(), cache.anc.clone());
        // E103-M2: a new element (no old style) counts as restyled / changed.
        let restyled = old_raw.is_none_or(|o| !Rc::ptr_eq(&style, o) && style != *o);
        // Counters run in document order: a changed reset / increment shifts
        // later elements' counters; the root font size is `apply_animations`'.
        let ops = |s: &ComputedStyle| {
            // E154-M5: one that is not displayed changes none.
            let shown = |ops: &Vec<_>| if s.display == Display::None { Vec::new() } else { ops.clone() };
            [shown(&s.counter_reset), shown(&s.counter_increment), shown(&s.counter_set)]
        };
        let font_size = old_raw.map_or(f32::NAN, |o| o.font_size);
        if restyled
            && (ops(&style) != old_raw.map(|o| ops(o)).unwrap_or_default()
                || tag == "html"
                    && (style.font_size != font_size || old_raw.is_some_and(|o| in_root(self.vp, Some(&style)).root != in_root(self.vp, Some(o)).root))
                    && self.cache.animated.is_empty())
        {
            return Err(());
        }
        // E204-M1: what the elements in it may ask it as a container.
        // shortcut: such a change styles the page in full; force what is in the element
        // when a page changes the custom properties of many of those.
        if restyled && tree.queries {
            let asked = |a: &ComputedStyle, b: &ComputedStyle| {
                a.container_type != b.container_type
                    || a.container_scroll != b.container_scroll
                    || a.container_anchored != b.container_anchored
                    || a.direction != b.direction
                    || a.container_name != b.container_name
                    || a.writing_mode != b.writing_mode
                    || a.font_size != b.font_size
                    || a.custom_props != b.custom_props
            };
            let new = |s: &ComputedStyle| s.container_type != ContainerType::Normal || s.container_scroll || s.container_anchored || s.container_name.is_some();
            // (A new element that is like the one around it changes no answer.)
            if old_raw.map_or_else(|| new(&style) || asked(&style, parent), |o| asked(&style, o)) {
                return Err(());
            }
        }
        let sampled = self.sample(&style, parent, |t| t.get(node))?;
        let changed = old.is_none_or(|o| sampled.as_ref().unwrap_or(&*style) != &**o);
        let mut pseudos = Vec::with_capacity(PSEUDO_SIDES.len());
        let within = container::Around { from: Some(node), ..around };
        let mut pseudo_changed = false;
        for side in PSEUDO_SIDES {
            // E154-M5: the state it started with, which is what it was: what changes a
            // counter stays as it is. It must leave the one it left then.
            let counted = tree.counted.get(&node).and_then(|c| c.iter().find(|c| c.0 == side));
            let mut counters = counted.map(|c| c.1 .0.clone()).unwrap_or_default();
            let mut p = cascade_pseudo(
                doc,
                node,
                side.clone(),
                &style,
                sheets,
                &index,
                &anc,
                EmContext { viewport: within.viewport(), ..ctx },
                Some(within),
                &mut counters,
                &foreign_rules(doc, node, Some(&side), self.scoped, Some(within)),
                false,
            );
            let read = counters.touched.take().is_some();
            if counted.map_or(read, |c| c.1 .1 != counters) {
                return Err(());
            }
            // The sampling passes cover `::before` / `::after` only.
            if let Some(entry) = p.as_mut().filter(|_| side == PseudoElement::Before) {
                let own = &entry.0;
                if let Some(s) = self.sample(own, &style, |t| t.before.get(&node).map(|e| &e.0))? {
                    entry.0 = s;
                }
            } else if let Some(entry) = p.as_mut().filter(|_| side == PseudoElement::After) {
                let own = &entry.0;
                if let Some(s) = self.sample(own, &style, |t| t.after.get(&node).map(|e| &e.0))? {
                    entry.0 = s;
                }
            }
            pseudo_changed |= p.as_deref() != tree.cascaded(node, side);
            pseudos.push(p);
        }
        let rfs = if tag == "html" { style.font_size } else { rfs };
        if tag == "html" {
            self.vp = in_root(self.vp, Some(&style)); // (before its children)
        }
        // E164-M1: only the children that this is about.
        let children = doc.composed_children(node);
        let same = restyled && !forced && !children.is_empty() && old_raw.is_some_and(|o| style.passes_on_as(o));
        for child in children {
            let takes = || {
                let old = tree.unsampled.get(&child).or(tree.styles.get(&child));
                old.is_none_or(|s| s.takes_parent)
            };
            self.node(child, &style, rfs, forced || restyled && (!same || takes()))?;
        }
        self.changed |= changed || pseudo_changed;
        if restyled || changed || pseudo_changed {
            let entry = match sampled {
                Some(s) => (node, Rc::new(s), Some(style), pseudos),
                None => (node, style, None, pseudos),
            };
            self.out.push(entry);
        }
        Ok(())
    }

    /// What `apply_animations` then `apply_transitions` make of `style`, or
    /// `None` when it declares neither; `from` picks its transition start in
    /// the from-tree. `Err` when that tree is needed but was not given.
    fn sample<'t>(
        &self,
        style: &ComputedStyle,
        parent: &ComputedStyle,
        from: impl FnOnce(&'t StyledTree) -> Option<&'t ComputedStyle>,
    ) -> Result<Option<ComputedStyle>, ()>
    where
        Self: 't,
    {
        let Some(t) = self.at_seconds else {
            return Ok(None); // E108-M4
        };
        if style.animation.is_empty() && style.transitions.is_empty() {
            return Ok(None);
        }
        let mut s = style.clone();
        if !s.animation.is_empty() {
            let anims = s.animation.clone();
            let ctx = EmContext {
                parent_font_size: parent.font_size,
                root_font_size: self.anim_rfs,
                viewport: self.vp,
                counter_styles: self.counter_styles,
            };
            animate::sample_css(&mut s, parent, &anims, &self.keyframes, t, ctx);
        }
        if !s.transitions.is_empty() {
            if let Some(from) = from(self.from_tree.ok_or(())?) {
                let transitions = s.transitions.clone();
                sample_transitions_into(&mut s, &transitions, from, t);
            }
        }
        Ok(Some(s))
    }
}

/// The style the root element inherits from (E95-M2: shared with
/// `restyle_interaction`).
fn root_parent_style(doc: &Document, author_sheets: &[Stylesheet], scopes: &HashMap<NodeId, scoped::SheetList>, vp: Viewport) -> ComputedStyle {
    let mut parent_initial = ComputedStyle::initial();
    // E149-M5: what `color-scheme: normal` is on this page.
    parent_initial.normal_dark = meta_scheme(doc, vp);
    parent_initial.dark = parent_initial.normal_dark;
    // E30-M2: seed the root's custom properties with every @property's
    // initial-value, so an unresolved `var(--registered)` falls back to it
    // (inherited down the tree). A real `--x` declaration overrides it.
    let mut registered = HashMap::new();
    // E228-M2: those in a shadow tree are for the page as well, before its own.
    let none = HashMap::new();
    let ctx = properties::EmContext { parent_font_size: 16.0, root_font_size: 16.0, viewport: vp, counter_styles: &none };
    let shadow = scopes.values().flat_map(|s| s.iter());
    for pr in shadow.chain(author_sheets).filter(|s| applies(s, vp)).flat_map(|s| &s.property_rules) {
        let Some(syntax) = registered::registration(&pr.syntax, pr.initial.as_deref()) else { continue };
        // (`currentcolor` is that of each element.)
        let current = |v: &&String| v.trim().eq_ignore_ascii_case("currentcolor");
        let compute = |v| Some(v).filter(current).cloned().or_else(|| syntax.compute(v, &parent_initial, ctx));
        let initial = pr.initial.as_ref().and_then(compute);
        let initial = initial.map(|v| Rc::from(starfish_css::parse_custom_value(&v)));
        registered.insert(pr.name.as_str().into(), custom::Registration { inherits: pr.inherits, initial, syntax });
    }
    if !registered.is_empty() {
        parent_initial.custom_props = std::rc::Rc::new(custom::CustomProps::initial(registered));
    }
    parent_initial
}

/// Whether `<meta name=color-scheme>` makes the page dark (HTML §4.2.5.1).
// shortcut: one in the `<head>`; look at the whole document when a page has it elsewhere.
fn meta_scheme(doc: &Document, vp: Viewport) -> bool {
    let child = |of, tag| doc.children(of).into_iter().find(|&c| doc.tag_name(c) == Some(tag));
    let head = child(doc.root(), "html").and_then(|html| child(html, "head"));
    let named = |&n: &NodeId| {
        let name = doc.get_attribute(n, "name").filter(|_| doc.tag_name(n) == Some("meta"));
        name.is_some_and(|v| v.eq_ignore_ascii_case("color-scheme"))
    };
    head.into_iter()
        .flat_map(|head| doc.children(head))
        .filter(named)
        .find_map(|n| properties::dark_scheme(doc.get_attribute(n, "content")?, vp.prefs, false))
        .unwrap_or(false)
}

/// E42-M3: gather every `@counter-style` (author sheets, last wins) into a
/// name → resolved-data map, threaded into each element's cascade context
/// (`EmContext`) so `list-style-type: <name>` resolves against it. Empty (the
/// common case) keeps pages byte-identical.
fn counter_style_map(author_sheets: &[Stylesheet]) -> HashMap<String, CounterStyleData> {
    let mut counter_styles: HashMap<String, CounterStyleData> = HashMap::new();
    let rules: HashMap<&str, &starfish_css::CounterStyleRule> =
        author_sheets.iter().flat_map(|s| &s.counter_style_rules).map(|cr| (cr.name.as_str(), cr)).collect();
    for cr in author_sheets.iter().flat_map(|s| &s.counter_style_rules) {
        // E108-M6: `system: extends <name>` takes the system and symbols of the
        // one it names, and its prefix and suffix unless it has its own.
        // shortcut: another `@counter-style` a few levels deep, or (E120-M1)
        // a numeric, alphabetic or cyclic built-in one.
        let mut base = cr;
        for _ in 0..8 {
            let mut words = base.system.split_whitespace();
            match (words.next(), words.next().and_then(|n| rules.get(n.to_ascii_lowercase().as_str()))) {
                (Some("extends"), Some(next)) => base = next,
                _ => break,
            }
        }
        let builtin = match base.system.split_whitespace().collect::<Vec<_>>()[..] {
            ["extends", name] => crate::counters::builtin_symbols(name),
            _ => None,
        };
        let (system, symbols) = builtin.unwrap_or_else(|| {
            (
                CounterSystem::from_keyword(&base.system),
                base.symbols.clone(),
            )
        });
        let prefix = if cr.prefix.is_empty() { &base.prefix } else { &cr.prefix };
        counter_styles.insert(
            cr.name.clone(),
            CounterStyleData {
                system,
                symbols,
                prefix: prefix.clone(),
                suffix: cr.suffix.clone().or_else(|| base.suffix.clone()),
            },
        );
    }
    counter_styles
}

/// The active rules of the UA sheet and of `sheets`. E151-M16: a layer of the same
/// name in two sheets is one, in the order of all of them.
fn active_sheets<'a>(
    ua: &'a Stylesheet,
    sheets: &'a [Stylesheet],
    vp: Viewport,
) -> ActiveSheets<'a> {
    let layers = layer_names(sheets, vp);
    // E234-M2
    let origin = |s: &Stylesheet| if s.user_agent { Origin::UserAgent } else { Origin::Author };
    let author = sheets.iter().map(|s| (origin(s), active_rules(s, vp, &layers)));
    std::iter::once((Origin::UserAgent, active_rules(ua, vp, &[]))).chain(author).collect()
}

/// E151-M16: the layers of `sheets` in order: not those in a condition that does not
/// hold.
fn layer_names(sheets: &[Stylesheet], vp: Viewport) -> Vec<String> {
    let mut layers = Vec::new();
    for s in sheets.iter().filter(|s| applies(s, vp)) {
        s.order_layers(&mut layers, |gates| gates_match(gates, vp));
    }
    layers
}

fn layer_rank(layers: &[String], name: Option<&String>) -> u32 {
    let at = name.and_then(|name| layers.iter().position(|n| n == name));
    at.map_or(UNLAYERED, |at| at as u32)
}

/// Flatten one stylesheet to its viewport-active rules in TRUE source order,
/// each paired with its layer rank (E24-M2; `UNLAYERED` outside `@layer`): a
/// k-way merge of the top-level `rules` with the captured `@media`/`@supports`/
/// `@layer` blocks. Blocks are emitted just BEFORE the top-level rule at their
/// `source_index` (i.e. where they appeared in source), blocks sharing an index
/// ordered by `at_ordinal`. Non-matching media/supports blocks are excluded.
/// With no captured blocks this yields the top-level rules in identical order
/// (byte-identical regression path).
fn active_rules<'a>(
    sheet: &'a Stylesheet,
    vp: Viewport,
    layers: &[String],
) -> Vec<(&'a Rule, u32)> {
    if !applies(sheet, vp) {
        return Vec::new();
    }
    let own = layer_rank(layers, sheet.layer.as_ref());
    if sheet.media_blocks.is_empty()
        && sheet.supports_blocks.is_empty()
        && sheet.layer_blocks.is_empty()
    {
        return sheet.rules.iter().map(|r| (r, own)).collect();
    }
    let mb = &sheet.media_blocks;
    let sb = &sheet.supports_blocks;
    let lb = &sheet.layer_blocks;
    let mut out: Vec<(&Rule, u32)> = Vec::new();
    let (mut mi, mut si, mut li) = (0usize, 0usize, 0usize);
    // idx == rules.len() flushes the trailing blocks.
    for idx in 0..=sheet.rules.len() {
        // Emit every block opening at or before this rule's index, smallest
        // at_ordinal first across the three kinds.
        loop {
            let m = mb.get(mi).filter(|b| b.source_index <= idx);
            let s = sb.get(si).filter(|b| b.source_index <= idx);
            let l = lb.get(li).filter(|b| b.source_index <= idx);
            let Some(min) = [
                m.map(|b| b.at_ordinal),
                s.map(|b| b.at_ordinal),
                l.map(|b| b.at_ordinal),
            ]
            .into_iter()
            .flatten()
            .min() else {
                break;
            };
            if m.map(|b| b.at_ordinal) == Some(min) {
                let b = &mb[mi];
                mi += 1;
                if media::media_matches(&b.query, vp) && gates_match(&b.gates, vp) {
                    out.extend(b.rules.iter().map(|r| (r, own)));
                }
            } else if s.map(|b| b.at_ordinal) == Some(min) {
                let b = &sb[si];
                si += 1;
                if supports::supports_matches(&b.condition, vp) && gates_match(&b.gates, vp) {
                    out.extend(b.rules.iter().map(|r| (r, own)));
                }
            } else {
                let b = &lb[li];
                li += 1;
                if !gates_match(&b.gates, vp) {
                    continue; // E151-M16
                }
                let rank = layer_rank(layers, Some(&b.name));
                out.extend(b.rules.iter().map(|r| (r, rank)));
            }
        }
        if idx < sheet.rules.len() {
            out.push((&sheet.rules[idx], own));
        }
    }
    out
}

/// E151-M5: whether the `media` of the sheet's element matches, and the conditions it
/// is imported under.
fn applies(sheet: &Stylesheet, vp: Viewport) -> bool {
    sheet.media.as_ref().is_none_or(|q| media::media_matches(q, vp)) && gates_match(&sheet.gates, vp)
}

/// E121-M2: whether the conditions of the blocks a block is in all hold.
fn gates_match(gates: &[starfish_css::Gate], vp: Viewport) -> bool {
    gates.iter().all(|g| match g {
        starfish_css::Gate::Media(q) => media::media_matches(q, vp),
        starfish_css::Gate::Supports(c) => supports::supports_matches(c, vp),
    })
}

/// E33-M3: gather the CSS text of every `<style>` element within `sr`'s shadow
/// subtree, in document order. Plain-children DFS: nested shadow roots are not
/// in the child chain, so they (correctly) form separate scopes. E151-M5: with its
/// `media`.
fn gather_shadow_styles(doc: &Document, sr: NodeId) -> Vec<(std::rc::Rc<[SheetFile]>, Option<&str>, Option<NodeId>)> {
    let one = |css: String| [SheetFile { css, from: None }].into();
    let mut out = Vec::new();
    let mut stack = doc.children(sr);
    stack.reverse(); // process in document order
    while let Some(n) = stack.pop() {
        let on = !doc.cssom().disabled.contains(&n);
        // E230-M2: what had to be loaded, or may not apply.
        let loaded = doc.shadow_sheet(n).filter(|_| on);
        if let Some(files) = loaded {
            out.push((files, doc.get_attribute(n, "media"), Some(n)));
        } else if doc.tag_name(n) == Some("style") && on {
            let mut text = String::new();
            for c in doc.children(n) {
                if let starfish_dom::NodeKind::Text(t) = doc.kind(c) {
                    text.push_str(t);
                }
            }
            // E108-M3: the rules the CSSOM made of it.
            let text = match doc.cssom().rewritten.get(&n) {
                Some((source, css)) if *source == text => css.to_string(),
                _ => text,
            };
            out.push((one(text), doc.get_attribute(n, "media"), Some(n)));
        }
        let mut kids = doc.children(n);
        kids.reverse();
        stack.extend(kids);
    }
    let adopted = doc.cssom().adopted.get(&sr).into_iter().flatten(); // E108-M3
    out.extend(adopted.map(|css| (one(css.clone()), None, None)));
    out
}

/// E33-M3: shadow-scope bundle threaded alongside the document scope. Empty maps
/// on the non-shadow path → every node uses the document `sheets`/`cache`.
struct Scopes<'a> {
    /// sr → its active rules (UA + scoped sheets).
    scoped_active: &'a scoped::Scoped<'a>,
    /// The match caches of its `lists`.
    scoped_caches: &'a mut [CascadeCache],
}

// --- E64-M3: HTML `dir=auto` first-strong-character directionality ---

/// Whether `node`'s directionality should be auto-resolved from its text
/// content (HTML `dir=auto`). True when the element carries `dir` whose value
/// is the ASCII-case-insensitive keyword `auto`, OR it is a `<bdi>` with no
/// `dir` attribute (bdi's default directionality is auto). An explicit
/// `<bdi dir=ltr>` / `<bdi dir=rtl>` has a `dir` value other than `auto`, so it
/// returns false here and keeps the cascaded value from M1's `[dir=ltr/rtl]`.
fn is_auto_direction(doc: &Document, node: NodeId) -> bool {
    match doc.get_attribute(node, "dir") {
        Some(v) => v.eq_ignore_ascii_case("auto"),
        None => doc.tag_name(node) == Some("bdi"),
    }
}

/// Append `node`'s descendant text (document order) into `out`, skipping the
/// subtrees of elements that establish their own directionality per the HTML
/// `dir=auto` algorithm: `bdi`, `script`, `style`, `textarea`, and any element
/// carrying its own `dir` attribute. `node` itself is always descended into.
fn collect_auto_text(doc: &Document, node: NodeId, out: &mut String) {
    for child in doc.children(node) {
        match doc.kind(child) {
            starfish_dom::NodeKind::Text(t) => out.push_str(t),
            starfish_dom::NodeKind::Element(_) => {
                let tag = doc.tag_name(child).unwrap_or("");
                let excluded = matches!(tag, "bdi" | "script" | "style" | "textarea")
                    || doc.get_attribute(child, "dir").is_some();
                if !excluded {
                    collect_auto_text(doc, child, out);
                }
            }
            _ => {}
        }
    }
}

/// E108-M5: an element's directionality (HTML "the directionality"), "ltr"
/// or "rtl": its own `dir`, else its `dir=auto` text, else its parent's.
/// E143-M3: a text control's `dir=auto` reads its value.
pub fn directionality(doc: &Document, el: NodeId) -> &'static str {
    let mut cur = Some(el);
    while let Some(n) = cur {
        if doc.tag_name(n).is_some() {
            match doc.get_attribute(n, "dir").map(|v| v.to_ascii_lowercase()).as_deref() {
                Some("ltr") => return "ltr",
                Some("rtl") => return "rtl",
                _ if is_auto_direction(doc, n) => {
                    let mut text = String::new();
                    match doc.tag_name(n) {
                        Some("input" | "textarea") => text = doc.control_value(n),
                        _ => collect_auto_text(doc, n, &mut text),
                    }
                    return match first_strong_direction(&text) {
                        Direction::Rtl => "rtl",
                        _ => "ltr",
                    };
                }
                None if doc.input_kind(n) == Some("tel") => return "ltr",
                _ => {}
            }
        }
        cur = doc.parent(n);
    }
    "ltr"
}

/// First-strong-character directionality (HTML/UBA rules P2–P3): the direction
/// of the first strong (L vs R/AL) character in `text`, defaulting to LTR when
/// none is found. `unicode_bidi::BidiInfo::new(text, None)` resolves the
/// auto paragraph level by exactly this rule, so its first paragraph's level
/// gives the answer.
fn first_strong_direction(text: &str) -> Direction {
    let info = unicode_bidi::BidiInfo::new(text, None);
    match info.paragraphs.first() {
        Some(p) if p.level.is_rtl() => Direction::Rtl,
        _ => Direction::Ltr,
    }
}

/// An element's own computed style: the cascade, then `dir=auto` (E95-M2:
/// shared by `style_node` and `restyle_interaction`).
#[allow(clippy::too_many_arguments)]
fn element_style(
    doc: &Document,
    node: NodeId,
    parent_style: &Rc<ComputedStyle>,
    sheets: &ActiveSheets,
    ctx: EmContext,
    cache: &mut CascadeCache,
    around: Option<container::Around>,
    foreign: &[ForeignRule],
) -> Rc<ComputedStyle> {
    // E96-M4: shared with earlier elements whose cascade read the same inputs.
    let mut style = cascade_shared(
        doc,
        node,
        sheets,
        ctx,
        parent_style,
        cache,
        around,
        foreign,
    );
    // E64-M3: `dir=auto` (and a bare `<bdi>`) resolve `direction` from the first
    // strong directional character of their text content, overriding the cascade.
    // Applied before the subtree recurses so inherited `direction` flows down.
    // No `dir=auto`/`<bdi>` => untouched (byte-identical path).
    if is_auto_direction(doc, node) {
        let mut text = String::new();
        collect_auto_text(doc, node, &mut text);
        Rc::make_mut(&mut style).direction = first_strong_direction(&text);
    }
    style
}

#[allow(clippy::too_many_arguments)]
fn style_node(
    doc: &Document,
    node: NodeId,
    parent_style: &Rc<ComputedStyle>,
    sheets: &ActiveSheets,
    vp: Viewport,
    root_font_size: &mut f32,
    tree: &mut StyledTree,
    cache: &mut CascadeCache,
    scopes: &mut Scopes,
    counters: &mut counters::CounterState,
    // E204-M2: the element its box is in.
    parent: Option<NodeId>,
    // E42-M3: the document's registered `@counter-style` map.
    counter_styles: &HashMap<String, CounterStyleData>,
) {
    // Only element nodes are styled; descend through their children.
    if doc.tag_name(node).is_none() {
        return;
    }

    let around = container::Around { doc, tree, from: parent, rem: *root_font_size, vp };
    let ctx = EmContext {
        parent_font_size: parent_style.font_size,
        root_font_size: *root_font_size,
        viewport: around.viewport(),
        counter_styles, // E42-M3
    };
    // E33-M3: pick the scope-appropriate sheets + cache by the node's PHYSICAL
    // position. A node inside a shadow tree matches that scope's sheets only
    // (encapsulation); a light node keeps the document scope (byte-identical
    // when there are no shadow roots). `:host` and `::slotted` rules are added
    // on top of its own cascade (`foreign_rules`).
    let scope_sr = doc.enclosing_shadow_root(node);
    let (scope_sheets, scope_cache): (&ActiveSheets, &mut CascadeCache) =
        match scope_sr.and_then(|sr| scopes.scoped_active.at(sr)) {
            Some(i) => (&scopes.scoped_active.lists[i], &mut scopes.scoped_caches[i]),
            None => (sheets, cache),
        };
    // E91-M4: the scope's rule index, kept past the subtree walk for `::after`.
    let index = scope_cache.index.clone();
    let anc = scope_cache.anc.clone(); // E93-M3
    let style = element_style(
        doc,
        node,
        parent_style,
        scope_sheets,
        ctx,
        scope_cache,
        Some(around),
        &foreign_rules(doc, node, None, scopes.scoped_active, Some(around)),
    );

    // The first styled element (the root element, e.g. <html>) defines `rem`.
    if doc.tag_name(node) == Some("html") {
        *root_font_size = style.font_size;
    }
    let vp = if doc.tag_name(node) == Some("html") { in_root(vp, Some(&style)) } else { vp };

    // E204-M2: what is in it may ask about it.
    tree.styles.insert(node, style.clone());
    // E16-M1: apply this element's counter operations. `counter-reset` opens a
    // scope; `counter-increment` accumulates and persists for later siblings.
    // E120-M2: an element that is not displayed changes none.
    if style.display != Display::None {
        counters.apply(&style);
    }
    counters.enter();

    // E7-M2: ::before / ::after generated-content pseudos. `counter()`/
    // `counters()` in their content read the now-updated counter state.
    // E35-M1: `::marker` joins the pseudo cascade loop.
    // E35-M2: `::placeholder` likewise.
    // E35-M3: `::first-letter` likewise.
    // E53-M3: `::before` is resolved BEFORE the subtree and `::after` AFTER it, so
    // an `open-quote` in `::before` raises the quote depth seen by descendants and
    // a `close-quote` in `::after` lowers it once the subtree is done (correct
    // nesting for `<q><q></q></q>`).
    let mut counted = Vec::new(); // E103-M2, E154-M5
    // E204-M4: the element itself is a container of them.
    let rem = *root_font_size;
    for side in [
        PseudoElement::Before,
        PseudoElement::Marker,
        PseudoElement::Placeholder,
        PseudoElement::FirstLetter,
        PseudoElement::FirstLine, // E115-M3
    ] {
        // E33-M3: pseudo-elements cascade in the node's own scope sheets.
        let entry = cascade_pseudo(
            doc,
            node,
            side.clone(),
            &style,
            scope_sheets,
            &index,
            &anc,
            EmContext { viewport: container::Around { doc, tree, from: Some(node), rem, vp }.viewport(), ..ctx },
            Some(container::Around { doc, tree, from: Some(node), rem, vp }),
            counters,
            &foreign_rules(doc, node, Some(&side), scopes.scoped_active, Some(container::Around { doc, tree, from: Some(node), rem, vp })),
            false,
        );
        counted.extend(counters.take_touched().map(|c| (side.clone(), c)));
        if let Some(entry) = entry {
            match side {
                PseudoElement::Before => tree.before.insert(node, entry),
                PseudoElement::Marker => tree.marker.insert(node, entry),
                PseudoElement::Placeholder => tree.placeholder.insert(node, entry),
                PseudoElement::FirstLetter => tree.first_letter.insert(node, entry),
                PseudoElement::FirstLine => tree.first_line.insert(node, entry),
                // E101-M2: `Selection` is not cascaded.
                PseudoElement::After
                | PseudoElement::Slotted(..)
                | PseudoElement::Part(..)
                | PseudoElement::Selection
                | PseudoElement::Highlight(_)
                | PseudoElement::Transition(_)
                | PseudoElement::Unshown => {
                    unreachable!("::after resolved after the subtree; only B/M/P/F iterated")
                }
            };
        }
    }

    // E33-M2: composed-tree walk. A shadow host recurses into its shadow tree
    // and a `<slot>` expands to its assigned light children (or fallback content
    // when empty); a non-shadow, non-slot element has `composed_children ==
    // children`, so this is byte-identical on the default path. Slotted/shadow
    // children inherit from this flattened parent (`&style`) — scoped matching is
    // M3.
    for child in doc.composed_children(node) {
        style_node(
            doc,
            child,
            &style,
            sheets,
            vp,
            root_font_size,
            tree,
            cache,
            scopes,
            counters,
            Some(node),
            counter_styles,
        );
    }

    // E53-M3: `::after` is resolved AFTER the subtree so a `close-quote` lowers the
    // quote depth only once all descendants (which may themselves open/close
    // quotes) have been processed. Other pseudos are resolved before the subtree.
    if let Some(entry) = cascade_pseudo(
        doc,
        node,
        PseudoElement::After,
        &style,
        scope_sheets,
        &index,
        &anc,
        EmContext { viewport: container::Around { doc, tree, from: Some(node), rem, vp }.viewport(), ..ctx },
        Some(container::Around { doc, tree, from: Some(node), rem, vp }),
        counters,
        &foreign_rules(doc, node, Some(&PseudoElement::After), scopes.scoped_active, Some(container::Around { doc, tree, from: Some(node), rem, vp })),
        false,
    ) {
        tree.after.insert(node, entry);
    }
    counted.extend(counters.take_touched().map(|c| (PseudoElement::After, c)));
    if !counted.is_empty() {
        tree.counted.insert(node, counted); // E103-M2
    }

    // E120-M2: what its pseudo-elements and children made ends here.
    counters.leave();
}

// --- E17-M1: animation sampling pass ---

/// Sample each animated element's [`Animation`] onto a static frame at
/// `at_seconds` (E17-M1). For every styled element with an `animation` whose
/// name matches a `@keyframes` rule, the supported animatable properties present
/// in the keyframes are interpolated at the eased progress and overwritten on the
/// element's [`ComputedStyle`]. Elements without an animation (or whose name
/// doesn't resolve) are left untouched, so a no-animation page is unchanged.
pub fn apply_animations(
    doc: &Document,
    author_sheets: &[Stylesheet],
    tree: &mut StyledTree,
    at_seconds: f32,
    vp: Viewport,
) {
    let scopes = tree.scopes.clone();
    let kf_by_name = Keyframes { doc, page: keyframes_by_name(author_sheets), scopes: &scopes };
    if kf_by_name.page.is_empty() && !tree.has_shadow_keyframes() {
        return;
    }

    let no_counter_styles = HashMap::new();
    let root_font_size = animate::root_font_size(doc, tree);
    let vp = in_root(vp, animate::root_style(doc, tree));
    let ctx = |parent: &ComputedStyle| EmContext {
        parent_font_size: parent.font_size,
        root_font_size,
        viewport: vp,
        counter_styles: &no_counter_styles,
    };
    let initial = Rc::new(ComputedStyle::initial());

    let ids: Vec<NodeId> = tree.styles.keys().copied().collect();
    for id in ids {
        // E59-M1: sample every animation on the element in order, so a later one
        // wins on a property both touch. A single animation reduces exactly to the
        // E17 one-animation path.
        let anims = match tree.styles.get(&id) {
            Some(s) if !s.animation.is_empty() => s.animation.clone(),
            _ => continue,
        };
        let parent = doc.parent(id).and_then(|p| tree.unsampled.get(&p).or(tree.styles.get(&p)));
        let parent = parent.unwrap_or(&initial).clone();
        let style = tree.styles.get_mut(&id).unwrap();
        tree.unsampled.entry(id).or_insert_with(|| style.clone()); // E95-M2
        let style = Rc::make_mut(style); // E96-M4: copy on write
        animate::sample_css(style, &parent, &anims, &kf_by_name, at_seconds, ctx(&parent));
    }

    // E59-M3: pseudo-element animations. The `::before`/`::after` cascade already
    // computes `animation`/`transition` onto the pseudo's ComputedStyle (via the
    // same `apply_declaration` path as elements), so sampling is the identical
    // helper applied to the pseudo style. A pseudo with no animation is untouched.
    for map in [&mut tree.before, &mut tree.after] {
        for (id, entry) in map.iter_mut() {
            let (style, _content) = &mut **entry;
            if style.animation.is_empty() {
                continue;
            }
            let anims = style.animation.clone();
            let parent = tree.unsampled.get(id).or(tree.styles.get(id)).unwrap_or(&initial);
            animate::sample_css(style, parent, &anims, &kf_by_name, at_seconds, ctx(parent));
        }
    }
}

/// E100-M4: one easing function (`linear`, `ease-in`, `cubic-bezier()`,
/// `steps()`, `linear()` …) parsed as `animation-timing-function` parses it,
/// for Web Animations' `easing`; `None` when it doesn't parse (a list, a
/// CSS-wide keyword, an unknown function).
pub fn parse_easing(value: &str) -> Option<Easing> {
    let sheet = starfish_css::parse_stylesheet(&format!("*{{animation-timing-function:{value}"));
    let decl = sheet.rules.into_iter().flat_map(|r| r.declarations).next()?;
    if decl.value.components.len() != 1 || properties::css_wide_keyword(&decl).is_some() {
        return None;
    }
    let mut style = ComputedStyle::initial();
    let no_counter_styles = HashMap::new();
    let ctx = EmContext {
        parent_font_size: 16.0,
        root_font_size: 16.0,
        viewport: Viewport::from_width(800.0),
        counter_styles: &no_counter_styles,
    };
    properties::apply_declaration(&mut style, &decl, ctx, &Default::default());
    style.animation.first().map(|a| a.timing.clone())
}

/// E229-M3: the `@keyframes` rules, by name and where the name is used.
pub(crate) struct Keyframes<'a> {
    doc: &'a Document,
    page: HashMap<&'a str, &'a KeyframesRule>,
    scopes: &'a HashMap<NodeId, scoped::SheetList>,
}

impl Keyframes<'_> {
    /// Those of the shadow tree `tree`, of one around it, or of the document (CSS Scoping §3.5).
    pub(crate) fn get(&self, name: &str, tree: Option<NodeId>) -> Option<&KeyframesRule> {
        let trees = std::iter::successors(tree, |&sr| self.doc.enclosing_shadow_root(sr));
        let mut lists = trees.filter_map(|sr| self.scopes.get(&sr));
        lists.find_map(|list| last_keyframes(list, name)).or_else(|| self.page.get(name).copied())
    }
}

fn last_keyframes<'s>(sheets: &'s [Stylesheet], name: &str) -> Option<&'s KeyframesRule> {
    sheets.iter().rev().find_map(|s| s.keyframes.iter().rev().find(|k| k.name == name))
}

/// E229-M3: what `f` makes of the `@keyframes` rule `name` is for a declaration in the shadow
/// tree `tree`, or in the document, which has `sheets`.
pub fn with_keyframes<R>(
    doc: &Document,
    sheets: &[Stylesheet],
    tree: Option<NodeId>,
    name: &str,
    f: impl FnOnce(&KeyframesRule) -> R,
) -> Option<R> {
    for sr in std::iter::successors(tree, |&sr| doc.enclosing_shadow_root(sr)) {
        if let Some(rule) = last_keyframes(&scoped::sheets_of(doc, sr), name) {
            return Some(f(rule));
        }
    }
    last_keyframes(sheets, name).map(f)
}

/// name → keyframes rule (last definition wins).
fn keyframes_by_name(author_sheets: &[Stylesheet]) -> HashMap<&str, &KeyframesRule> {
    let mut kf_by_name: HashMap<&str, &KeyframesRule> = HashMap::new();
    for sheet in author_sheets {
        for kf in &sheet.keyframes {
            kf_by_name.insert(kf.name.as_str(), kf);
        }
    }
    kf_by_name
}

// --- E17-M3: one-shot transition sampling ---

/// The transitionable properties supported in E17-M3 (canonical names). Each
/// element's `transitions` list watches a subset of these via `TransitionProp`.
const TRANSITIONABLE: &[&str] = &[
    "opacity",
    "color",
    "background-color",
    "border-color",
    "width",
    "height",
    "margin-top",
    "margin-right",
    "margin-bottom",
    "margin-left",
    "padding-top",
    "padding-right",
    "padding-bottom",
    "padding-left",
    "top",
    "right",
    "bottom",
    "left",
    "border-radius",
    "box-shadow",
    "transform",
];

/// Sample one-shot CSS transitions onto the current (`to`) styled tree (E17-M3).
/// For every element with a non-empty `transitions` list whose pre-script (`from`)
/// style is known, each watched property whose `from` and `to` values differ is
/// overwritten with the eased interpolation at `at_seconds`. At progress 0 the
/// value equals `from`; at progress 1 it equals `to` (a no-op).
///
/// Applied AFTER `apply_animations`, so an animation on a shared property wins.
pub fn apply_transitions(
    doc: &Document,
    from_tree: &StyledTree,
    tree: &mut StyledTree,
    at_seconds: f32,
    _vp: Viewport,
) {
    let _ = doc;
    let ids: Vec<NodeId> = tree.styles.keys().copied().collect();
    for id in ids {
        let transitions = match tree.styles.get(&id) {
            Some(s) if !s.transitions.is_empty() => s.transitions.clone(),
            _ => continue,
        };
        // The element must have existed pre-script for a from→to to be defined.
        let Some(from) = from_tree.styles.get(&id) else {
            continue;
        };
        let to = tree.styles.get_mut(&id).unwrap();
        tree.unsampled.entry(id).or_insert_with(|| to.clone()); // E95-M2
        let to = Rc::make_mut(to); // E96-M4: copy on write
        sample_transitions_into(to, &transitions, from, at_seconds); // E94-M5: no clone
    }

    // E59-M3: pseudo-element transitions. A `::before`/`::after` transition is
    // sampled from→to like an element one, when the from-snapshot has the matching
    // pseudo entry (same element id, same side). Single-property MVP per the
    // roadmap non-goal; reuses the identical per-style helper.
    for side in [PseudoElement::Before, PseudoElement::After] {
        let from_map = match side {
            PseudoElement::Before => &from_tree.before,
            _ => &from_tree.after,
        };
        let to_map = match side {
            PseudoElement::Before => &mut tree.before,
            _ => &mut tree.after,
        };
        for (id, entry) in to_map.iter_mut() {
            let (to_style, _content) = &mut **entry;
            if to_style.transitions.is_empty() {
                continue;
            }
            let Some(from_entry) = from_map.get(id) else {
                continue;
            };
            let transitions = to_style.transitions.clone();
            sample_transitions_into(to_style, &transitions, &from_entry.0, at_seconds);
        }
    }
}

/// E59-M3: sample `transitions` (already cloned off the `to` style) onto one
/// `ComputedStyle`, interpolating each watched property from `from` toward the
/// current `to` value at clock `at_seconds`. Factored out of `apply_transitions`
/// so element and `::before`/`::after` pseudo styles share the logic.
fn sample_transitions_into(
    to: &mut ComputedStyle,
    transitions: &[Transition],
    from: &ComputedStyle,
    at_seconds: f32,
) {
    for prop in TRANSITIONABLE {
        // Last transition entry that watches this property wins.
        let entry = transitions.iter().rev().find(|tr| match &tr.property {
            TransitionProp::All => true,
            TransitionProp::Name(n) => n == prop,
        });
        let Some(entry) = entry else { continue };
        let p = resolve_transition_progress(entry, at_seconds);
        lerp_field(to, prop, from, p);
    }
}

/// Eased progress of one transition `entry` at clock `at_seconds` (E17-M3):
/// before the delay → 0; at/after `delay + duration` (or zero duration) → 1;
/// otherwise the eased local fraction. E116-M3: at the start it is active
/// (`steps(n, start)` has jumped).
fn resolve_transition_progress(entry: &Transition, at_seconds: f32) -> f32 {
    let te = at_seconds - entry.delay_s;
    if te < 0.0 {
        0.0
    } else if entry.duration_s <= 0.0 || te >= entry.duration_s {
        1.0
    } else {
        entry.timing.eval(te / entry.duration_s)
    }
}

/// Interpolate one property from `from` toward `to`'s current value at fraction
/// `t`, writing the result back onto `to`. Only overwrites when the endpoints
/// differ (so an unchanged property stays byte-identical). Shares the
/// `interpolate` helpers with `apply_interpolated`.
fn lerp_field(to: &mut ComputedStyle, prop: &str, from: &ComputedStyle, t: f32) {
    use interpolate::{lerp_f32, lerp_length, lerp_rgba};

    // Each arm binds `a` (from) / `b` (to) and overwrites the field only when the
    // endpoints differ; `$new` computes the interpolated value from `a`/`b`/`t`.
    macro_rules! lerp_f {
        ($field:ident, |$a:ident, $b:ident| $new:expr) => {{
            let $a = &from.$field;
            let $b = &to.$field;
            if $a != $b {
                to.$field = $new;
            }
        }};
    }

    match prop {
        "opacity" => lerp_f!(opacity, |a, b| lerp_f32(*a, *b, t).clamp(0.0, 1.0)),
        "color" => lerp_f!(color, |a, b| lerp_rgba(*a, *b, t)),
        "background-color" => lerp_f!(background_color, |a, b| lerp_rgba(*a, *b, t)),
        "border-color" => {
            lerp_f!(border_color, |a, b| std::array::from_fn(|i| lerp_rgba(
                a[i], b[i], t
            )))
        }
        "width" => lerp_f!(width, |a, b| lerp_length(a, b, t)),
        "height" => lerp_f!(height, |a, b| lerp_length(a, b, t)),
        "margin-top" => lerp_f!(margin_top, |a, b| lerp_length(a, b, t)),
        "margin-right" => lerp_f!(margin_right, |a, b| lerp_length(a, b, t)),
        "margin-bottom" => lerp_f!(margin_bottom, |a, b| lerp_length(a, b, t)),
        "margin-left" => lerp_f!(margin_left, |a, b| lerp_length(a, b, t)),
        "padding-top" => lerp_f!(padding_top, |a, b| lerp_length(a, b, t)),
        "padding-right" => lerp_f!(padding_right, |a, b| lerp_length(a, b, t)),
        "padding-bottom" => lerp_f!(padding_bottom, |a, b| lerp_length(a, b, t)),
        "padding-left" => lerp_f!(padding_left, |a, b| lerp_length(a, b, t)),
        "top" => lerp_f!(top, |a, b| lerp_length(a, b, t)),
        "right" => lerp_f!(right, |a, b| lerp_length(a, b, t)),
        "bottom" => lerp_f!(bottom, |a, b| lerp_length(a, b, t)),
        "left" => lerp_f!(left, |a, b| lerp_length(a, b, t)),
        "border-radius" => lerp_f!(border_radius, |a, b| interpolate::lerp_radius(*a, *b, t)),
        "box-shadow" => lerp_f!(box_shadow, |a, b| interpolate::lerp_box_shadow(a, b, t)),
        "transform" => lerp_f!(transform, |a, b| interpolate::lerp_transform(a, b, t)),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use starfish_css::parse_stylesheet;
    use starfish_dom::NodeKind;
    use starfish_html::parse;

    /// Find the first element with the given tag in document order.
    fn find(doc: &Document, tag: &str) -> NodeId {
        find_opt(doc, tag).unwrap_or_else(|| panic!("no <{tag}> found"))
    }

    fn find_opt(doc: &Document, tag: &str) -> Option<NodeId> {
        let mut stack = vec![doc.root()];
        while let Some(n) = stack.pop() {
            if doc.tag_name(n) == Some(tag) {
                return Some(n);
            }
            // push children (reverse for document order isn't required here)
            for c in doc.children(n) {
                stack.push(c);
            }
        }
        None
    }

    /// Find the first element with a given id.
    fn find_id(doc: &Document, id: &str) -> NodeId {
        let mut stack = vec![doc.root()];
        while let Some(n) = stack.pop() {
            if doc.get_attribute(n, "id") == Some(id) {
                return n;
            }
            for c in doc.children(n) {
                stack.push(c);
            }
        }
        panic!("no element with id={id}")
    }

    fn red() -> Rgba {
        Rgba {
            r: 255,
            g: 0,
            b: 0,
            a: 255,
        }
    }
    fn blue() -> Rgba {
        Rgba {
            r: 0,
            g: 0,
            b: 255,
            a: 255,
        }
    }
    fn green() -> Rgba {
        Rgba {
            r: 0,
            g: 128,
            b: 0,
            a: 255,
        }
    }
    fn black() -> Rgba {
        Rgba {
            r: 0,
            g: 0,
            b: 0,
            a: 255,
        }
    }

    fn style(html: &str, css: &str) -> (Document, StyledTree) {
        let doc = parse(html);
        let sheet = parse_stylesheet(css);
        let tree = style_tree(&doc, &[sheet]);
        (doc, tree)
    }

    // --- §9.1 selector matching (exercised end-to-end via the cascade) ---

    #[test]
    fn lh_is_the_line_height_of_the_element_and_in_that_of_the_parent() {
        // E218-M4
        let css = "html{font-size:10px;line-height:3;margin-top:2rlh} body{font-size:20px;line-height:50px} \
                   p{width:2lh;height:calc(1rlh + 1px);line-height:2lh;max-height:1LH} \
                   i{width:1lh;line-height:2em;font-size:30px} b{width:1lh;font:10px/2 serif;height:var(--h);--h:2lh}";
        let (doc, t) = style("<html><body><p>x</p><i>x</i><b>x</b></body></html>", css);
        let of = |n| t.computed(find(&doc, n));
        let p = of("p");
        assert_eq!((p.line_height, &p.width, &p.height), (LineHeight::Px(100.0), &Length::Px(200.0), &Length::Px(31.0)));
        assert_eq!((&p.max_height, &of("html").margin_top), (&Length::Px(100.0), &Length::Px(60.0)));
        assert_eq!((&of("i").width, &of("b").width, &of("b").height), (&Length::Px(60.0), &Length::Px(20.0), &Length::Px(40.0)));
    }

    #[test]
    fn var_cycles_names_empty_nested_and_keywords() {
        // E127: a cycle (also through a fallback) takes the outer fallback;
        // `--\30` is `--0`; an empty custom property is a value; a var() in
        // a function's arguments; a var() that gives `initial`.
        let css = "p { color: red } \
            #a { --x: var(--x, red); color: var(--x, blue) } \
            #b { --0: blue; color: var(--\\30) } \
            #c { --e: ; color: var(--e) blue } \
            #d { --g: 128; color: rgb(0, var(--g), 0) } \
            #e { color: var(--none, initial) }";
        let html = "<p id=a>a</p><p id=b>b</p><p id=c>c</p><p id=d>d</p><p id=e>e</p>";
        let (doc, t) = style(html, css);
        let color = |id| t.computed(find_id(&doc, id)).color;
        assert_eq!([color("a"), color("b"), color("c")], [blue(), blue(), blue()]);
        assert_eq!([color("d"), color("e")], [green(), black()]);
    }

    #[test]
    fn match_tag() {
        let (doc, t) = style("<p>hi</p>", "p { color: red }");
        assert_eq!(t.computed(find(&doc, "p")).color, red());
    }

    #[test]
    fn match_class() {
        let (doc, t) = style("<p class='x'>hi</p>", ".x { color: red }");
        assert_eq!(t.computed(find(&doc, "p")).color, red());
    }

    #[test]
    fn match_id() {
        let (doc, t) = style("<p id='m'>hi</p>", "#m { color: red }");
        assert_eq!(t.computed(find_id(&doc, "m")).color, red());
    }

    #[test]
    fn match_compound() {
        let (doc, t) = style(
            "<p class='a b' id='m'>hi</p>",
            "p.a.b#m { color: red } p.a.d { color: blue }",
        );
        // p.a.b#m matches; p.a.d does not.
        assert_eq!(t.computed(find(&doc, "p")).color, red());
    }

    #[test]
    fn match_multiclass_subset() {
        let (doc, t) = style("<p class='a b c'>hi</p>", ".a.c { color: red }");
        assert_eq!(t.computed(find(&doc, "p")).color, red());
        let (doc2, t2) = style("<p class='a b c'>hi</p>", ".a.d { color: red }");
        // .a.d does not match → stays initial black.
        assert_eq!(t2.computed(find(&doc2, "p")).color, black());
    }

    #[test]
    fn match_descendant() {
        let (doc, t) = style(
            "<div><section><p>hi</p></section></div>",
            "div p { color: red }",
        );
        assert_eq!(t.computed(find(&doc, "p")).color, red());
    }

    #[test]
    fn no_match_descendant_without_ancestor() {
        let (doc, t) = style("<section><p>hi</p></section>", "div p { color: red }");
        assert_eq!(t.computed(find(&doc, "p")).color, black());
    }

    #[test]
    fn descendant_backtracking() {
        // Selector `x > .b .c`. DOM has two `.b` ancestors of `.c`: the nearest
        // (inner) `.b` is NOT a direct child of `x`, so a greedy matcher that
        // commits to it for the `x > .b` segment would fail. A correct matcher
        // must backtrack to the outer `.b`, which IS `x`'s child → matches.
        let html = "<x><div class='b'><div class='wrap'>\
            <div class='b'><div class='c'>z</div></div>\
            </div></div></x>";
        let (doc, t) = style(html, "x > .b .c { color: red }");
        assert_eq!(t.computed(find_class(&doc, "c")).color, red());
    }

    #[test]
    fn descendant_backtracking_negative() {
        // Same shape as `descendant_backtracking` but the outer `.b` no longer
        // has an `x` parent, so no `.b` ancestor of `.c` is a child of `x`.
        // Even with backtracking, the selector must NOT match.
        let html = "<div class='b'><div class='wrap'>\
            <div class='b'><div class='c'>z</div></div>\
            </div></div>";
        let (doc, t) = style(html, "x > .b .c { color: red }");
        assert_eq!(t.computed(find_class(&doc, "c")).color, black());
    }

    fn find_class(doc: &Document, cls: &str) -> NodeId {
        let mut stack = vec![doc.root()];
        while let Some(n) = stack.pop() {
            if let Some(c) = doc.get_attribute(n, "class") {
                if c.split_ascii_whitespace().any(|x| x == cls) {
                    return n;
                }
            }
            for c in doc.children(n) {
                stack.push(c);
            }
        }
        panic!("no .{cls}")
    }

    #[test]
    fn child_combinator() {
        // div > p matches direct child only.
        let (doc, t) = style(
            "<div><p id='direct'>a</p><section><p id='grand'>b</p></section></div>",
            "div > p { color: red }",
        );
        assert_eq!(t.computed(find_id(&doc, "direct")).color, red());
        assert_eq!(t.computed(find_id(&doc, "grand")).color, black());
    }

    #[test]
    fn rule_max_specificity_over_selectors() {
        // A rule with selectors `p` and `p.win` — its specificity for a matching
        // .win element is the max, so it beats a competing lower-spec rule that
        // comes later in source order.
        let (doc, t) = style(
            "<p class='win'>x</p>",
            "p, p.win { color: red } p { color: blue }",
        );
        // first rule (max spec 0,1,1) beats later plain `p` (0,0,1).
        assert_eq!(t.computed(find(&doc, "p")).color, red());
    }

    // --- §9.2 cascade ---

    #[test]
    fn source_order_tiebreak() {
        let (doc, t) = style("<p>x</p>", "p { color: red } p { color: blue }");
        assert_eq!(t.computed(find(&doc, "p")).color, blue());
    }

    #[test]
    fn specificity_beats_order() {
        let (doc, t) = style(
            "<p id='m' class='c'>x</p>",
            "#m { color: red } .c { color: blue } p { color: green }",
        );
        // #id (1,0,0) wins regardless of order.
        assert_eq!(t.computed(find_id(&doc, "m")).color, red());
    }

    #[test]
    fn important_beats_higher_specificity() {
        let (doc, t) = style(
            "<p id='m' class='c'>x</p>",
            "#m { color: red } .c { color: blue !important }",
        );
        assert_eq!(t.computed(find_id(&doc, "m")).color, blue());
    }

    #[test]
    fn explicit_border_color_not_clobbered_by_current_color() {
        // color and border-color differ; the currentColor fallback must NOT
        // overwrite the explicitly-set border-color.
        let (doc, t) = style("<p>x</p>", "p { color: red; border-color: blue }");
        let p = t.computed(find(&doc, "p"));
        assert_eq!(p.color, red());
        assert_eq!(p.border_color, [blue(); 4]);
    }

    #[test]
    fn author_overrides_ua_display() {
        let (doc, t) = style("<div>x</div>", "div { display: inline }");
        assert_eq!(t.computed(find(&doc, "div")).display, Display::Inline);
    }

    // --- §9.3 inheritance ---

    #[test]
    fn color_inherits() {
        let (doc, t) = style(
            "<body><div><span>hi</span></div></body>",
            "body { color: red }",
        );
        assert_eq!(t.computed(find(&doc, "span")).color, red());
    }

    #[test]
    fn background_not_inherited() {
        let (doc, t) = style(
            "<body><span>hi</span></body>",
            "body { background-color: red }",
        );
        let transparent = Rgba {
            r: 0,
            g: 0,
            b: 0,
            a: 0,
        };
        let s = t.computed(find(&doc, "span"));
        assert_eq!(s.background_color, transparent);
        assert!(s.background_layers.is_empty());
    }

    #[test]
    fn font_size_inherits_and_em_resolves() {
        let (doc, t) = style(
            "<div><p>hi</p></div>",
            "div { font-size: 20px } p { margin: 2em }",
        );
        let p = t.computed(find(&doc, "p"));
        assert_eq!(p.font_size, 20.0);
        // 2em against p's own font-size (20) = 40.
        assert_eq!(p.margin_top, Length::Px(40.0));
    }

    #[test]
    fn font_size_percent_resolves_against_parent() {
        let (doc, t) = style(
            "<div><p>hi</p></div>",
            "div { font-size: 20px } p { font-size: 150% }",
        );
        assert_eq!(t.computed(find(&doc, "p")).font_size, 30.0);
    }

    #[test]
    fn rem_resolves_against_root() {
        let (doc, t) = style(
            "<html><body><p>hi</p></body></html>",
            "html { font-size: 10px } p { width: 3rem }",
        );
        assert_eq!(t.computed(find(&doc, "p")).width, Length::Px(30.0));
    }

    // --- §9.4 property parsing ---

    #[test]
    fn margin_shorthand_forms() {
        let (doc, t) = style("<p>x</p>", "p { margin: 10px }");
        let p = t.computed(find(&doc, "p"));
        assert_eq!(p.margin_top, Length::Px(10.0));
        assert_eq!(p.margin_left, Length::Px(10.0));

        let (doc2, t2) = style("<p>x</p>", "p { margin: 1px 2px }");
        let p2 = t2.computed(find(&doc2, "p"));
        assert_eq!(p2.margin_top, Length::Px(1.0));
        assert_eq!(p2.margin_bottom, Length::Px(1.0));
        assert_eq!(p2.margin_right, Length::Px(2.0));
        assert_eq!(p2.margin_left, Length::Px(2.0));

        let (doc3, t3) = style("<p>x</p>", "p { margin: 1px 2px 3px 4px }");
        let p3 = t3.computed(find(&doc3, "p"));
        assert_eq!(p3.margin_top, Length::Px(1.0));
        assert_eq!(p3.margin_right, Length::Px(2.0));
        assert_eq!(p3.margin_bottom, Length::Px(3.0));
        assert_eq!(p3.margin_left, Length::Px(4.0));
    }

    #[test]
    fn padding_auto_becomes_zero() {
        let (doc, t) = style("<p>x</p>", "p { padding: auto }");
        assert_eq!(t.computed(find(&doc, "p")).padding_top, Length::Px(0.0));
    }

    #[test]
    fn width_percent_auto_zero() {
        let (doc, t) = style("<p>x</p>", "p { width: 50% }");
        assert_eq!(t.computed(find(&doc, "p")).width, Length::Percent(50.0));
        let (doc2, t2) = style("<p>x</p>", "p { width: auto }");
        assert_eq!(t2.computed(find(&doc2, "p")).width, Length::Auto);
        let (doc3, t3) = style("<p>x</p>", "p { height: 0 }");
        assert_eq!(t3.computed(find(&doc3, "p")).height, Length::Px(0.0));
    }

    // --- E24-M3: color-mix / env / expanded attr ---

    #[test]
    fn color_mix_in_property_value() {
        // color-mix(in srgb, red, blue) → purple (128, 0, 128).
        let (doc, t) = style("<p>x</p>", "p { color: color-mix(in srgb, red, blue) }");
        assert_eq!(
            t.computed(find(&doc, "p")).color,
            Rgba {
                r: 128,
                g: 0,
                b: 128,
                a: 255
            }
        );
    }

    // E44-M3
    #[test]
    fn color_function_in_property_value() {
        // color(srgb 1 0 0) → red through the property parser.
        let (doc, t) = style("<p>x</p>", "p { color: color(srgb 1 0 0) }");
        assert_eq!(
            t.computed(find(&doc, "p")).color,
            Rgba {
                r: 255,
                g: 0,
                b: 0,
                a: 255
            }
        );
        // hwb(0 0% 0%) → red as well.
        let (doc2, t2) = style("<p>x</p>", "p { color: hwb(0 0% 0%) }");
        assert_eq!(
            t2.computed(find(&doc2, "p")).color,
            Rgba {
                r: 255,
                g: 0,
                b: 0,
                a: 255
            }
        );
    }

    #[test]
    fn env_resolves_to_fallback() {
        // A name nobody defines → env() uses its fallback length.
        let (doc, t) = style("<p>x</p>", "p { width: env(x, 10px) }");
        assert_eq!(t.computed(find(&doc, "p")).width, Length::Px(10.0));
        // E151-M9: an inset is 0, also inside of a function.
        let css = "p { width: max(12px, env(safe-area-inset-left, 20px) - 2px); height: env(y) }";
        let (doc, t) = style("<p>x</p>", css);
        assert_eq!(t.computed(find(&doc, "p")).width, Length::Px(12.0));
        assert_eq!(t.computed(find(&doc, "p")).height, Length::Auto);
        // No fallback → 0.
        let (doc2, t2) = style("<p>x</p>", "p { width: env(safe-area-inset-left) }");
        assert_eq!(t2.computed(find(&doc2, "p")).width, Length::Px(0.0));
    }

    #[test]
    fn env_in_shorthand_resolves_like_var() {
        // E42-M2: env() resolves on the var() slow path, so it works inside a
        // multi-value shorthand (top/bottom from fallback, left/right from 0).
        let (doc, t) = style(
            "<p>x</p>",
            "p { padding: env(y, 20px) env(x, 40px) }",
        );
        let s = t.computed(find(&doc, "p"));
        assert_eq!(s.padding_top, Length::Px(20.0));
        assert_eq!(s.padding_right, Length::Px(40.0));
        assert_eq!(s.padding_bottom, Length::Px(20.0));
    }

    #[test]
    fn attr_typed_length_in_width() {
        // attr(data-w px) sets the width from the attribute.
        let (doc, t) = style("<p data-w=\"120\">x</p>", "p { width: attr(data-w px) }");
        assert_eq!(t.computed(find(&doc, "p")).width, Length::Px(120.0));
        // Missing attribute → fallback.
        let (doc2, t2) = style("<p>x</p>", "p { width: attr(data-w px, 40px) }");
        assert_eq!(t2.computed(find(&doc2, "p")).width, Length::Px(40.0));
        // Missing attribute, no fallback → type default (0).
        let (doc3, t3) = style("<p>x</p>", "p { width: attr(data-w px) }");
        assert_eq!(t3.computed(find(&doc3, "p")).width, Length::Px(0.0));
    }

    // --- E27-M1: @media range syntax ---

    #[test]
    fn media_range_min_gte() {
        let css = "@media (width >= 400px) { p { color: red } }";
        let (d, t) = style_vp("<p>x</p>", css, Viewport::from_width(400.0));
        assert_eq!(t.computed(find(&d, "p")).color, red());
        let (d2, t2) = style_vp("<p>x</p>", css, Viewport::from_width(399.0));
        assert_eq!(t2.computed(find(&d2, "p")).color, black());
    }

    #[test]
    fn media_range_interval_half_open() {
        // [400, 800): 400 and 600 match, 800 and 399 don't.
        let css = "@media (400px <= width < 800px) { p { color: red } }";
        let matches = |w: f32| {
            let (d, t) = style_vp("<p>x</p>", css, Viewport::from_width(w));
            t.computed(find(&d, "p")).color == red()
        };
        assert!(matches(400.0));
        assert!(matches(600.0));
        assert!(!matches(800.0));
        assert!(!matches(399.0));
    }

    #[test]
    fn media_range_value_first_form() {
        // `(600px > width)` ⇒ width < 600.
        let css = "@media (600px > width) { p { color: red } }";
        let (d, t) = style_vp("<p>x</p>", css, Viewport::from_width(500.0));
        assert_eq!(t.computed(find(&d, "p")).color, red());
        let (d2, t2) = style_vp("<p>x</p>", css, Viewport::from_width(700.0));
        assert_eq!(t2.computed(find(&d2, "p")).color, black());
    }

    // --- E29-M1: type-indexed + last structural pseudos ---

    #[test]
    fn of_type_and_last_pseudos() {
        let html = "<div><p id=p1>a</p><span id=s1>b</span><p id=p2>c</p></div>";
        let (d, t) = style(html, "p:last-of-type { color: red }");
        assert_eq!(t.computed(find_id(&d, "p2")).color, red());
        assert_eq!(t.computed(find_id(&d, "p1")).color, black());
        let (d2, t2) = style(html, "span:only-of-type { color: red }");
        assert_eq!(t2.computed(find_id(&d2, "s1")).color, red());
        // `p:nth-last-child(1)` → the last child, when it's a <p> (p2).
        let (d3, t3) = style(html, "p:nth-last-child(1) { color: red }");
        assert_eq!(t3.computed(find_id(&d3, "p2")).color, red());
        assert_eq!(t3.computed(find_id(&d3, "p1")).color, black());
    }

    // --- E29-M2: `of S` argument + case-sensitivity flag ---

    #[test]
    fn nth_child_of_selector() {
        let html =
            "<div><p>x</p><span id=i1 class=item>a</span><p id=i2 class=item>b</p></div>";
        // :nth-child(1 of .item) → the FIRST .item (i1), skipping the non-.item <p>.
        let (d, t) = style(html, ":nth-child(1 of .item) { color: red }");
        assert_eq!(t.computed(find_id(&d, "i1")).color, red());
        assert_eq!(t.computed(find_id(&d, "i2")).color, black());
        // 2 of .item → i2.
        let (d2, t2) = style(html, ":nth-child(2 of .item) { color: red }");
        assert_eq!(t2.computed(find_id(&d2, "i2")).color, red());
    }

    #[test]
    fn attr_case_sensitive_flag() {
        let html = "<p id=a data-x=A>x</p><p id=b data-x=a>y</p>";
        let (d, t) = style(html, "[data-x=A s] { color: red }");
        assert_eq!(t.computed(find_id(&d, "a")).color, red());
        assert_eq!(t.computed(find_id(&d, "b")).color, black());
    }

    // --- E29-M3: link + UI pseudos ---

    #[test]
    fn link_and_placeholder_pseudos() {
        // :link → <a href> only.
        let (d, t) = style("<a id=l href=x>x</a><a id=n>y</a>", "a:link { color: red }");
        assert_eq!(t.computed(find_id(&d, "l")).color, red());
        assert_eq!(t.computed(find_id(&d, "n")).color, black());
        // :placeholder-shown → empty placeholdered input only.
        let (d2, t2) = style(
            "<input id=e placeholder=p><input id=f placeholder=p value=v>",
            ":placeholder-shown { color: red }",
        );
        assert_eq!(t2.computed(find_id(&d2, "e")).color, red());
        assert_eq!(t2.computed(find_id(&d2, "f")).color, black());
    }

    /// E140-M2: `font-variant-east-asian`, `text-spacing-trim`, and the features of
    /// a mark of half width.
    #[test]
    fn east_asian_features() {
        let of = |css: &str| {
            let (d, t) = style("<p>x</p>", &format!("p {{ {css} }}"));
            t.computed(find(&d, "p")).clone()
        };
        let s = of("font-variant-east-asian: ruby full-width jis78; text-spacing-trim: trim-both");
        let tags = |half| s.run_features(half).iter().map(|f| f.0).collect::<Vec<_>>();
        assert_eq!(tags(false), [*b"jp78", *b"fwid", *b"ruby"]);
        assert_eq!(tags(true)[3..], [*b"halt", *b"vhal"]);
        assert_eq!(s.text_spacing_trim, TextSpacingTrim::TrimBoth);
        assert!(of("font-variant-east-asian: jis78 jis83").run_features(false).is_empty());
    }

    #[test]
    fn lang_pseudo_matches_prefix() {
        let (d, t) = style(
            "<div lang=en-US><p id=p>x</p></div><p id=q>y</p>",
            ":lang(en) { color: red }",
        );
        assert_eq!(t.computed(find_id(&d, "p")).color, red());
        assert_eq!(t.computed(find_id(&d, "q")).color, black());
    }

    // --- E32-M1: clip-path ---

    #[test]
    fn clip_path_shapes_parse() {
        use computed::{ClipShape, LengthPct};
        let (d, t) = style("<p>x</p>", "p { clip-path: circle(40% at 50% 50%) }");
        assert!(matches!(
            t.computed(find(&d, "p")).clip_path,
            Some(ClipShape::Circle { .. })
        ));
        let (d2, t2) = style("<p>x</p>", "p { clip-path: polygon(0 0, 100% 0, 50% 100%) }");
        match &t2.computed(find(&d2, "p")).clip_path {
            Some(ClipShape::Polygon(pts)) => assert_eq!(pts.len(), 3),
            other => panic!("got {other:?}"),
        }
        let (d3, t3) = style("<p>x</p>", "p { clip-path: inset(10px) }");
        assert!(matches!(
            t3.computed(find(&d3, "p")).clip_path,
            Some(ClipShape::Inset { top: LengthPct::Px(10.0), .. })
        ));
        let (d4, t4) = style("<p>x</p>", "p { clip-path: none }");
        assert!(t4.computed(find(&d4, "p")).clip_path.is_none());
    }

    // --- E70-M2: clip-path <geometry-box> reference ---

    #[test]
    fn clip_path_geometry_box_parse() {
        use computed::{ClipGeometryBox, ClipShape};
        // shape + geometry-box (in either order).
        let (d, t) = style("<p>x</p>", "p { clip-path: circle(50%) padding-box }");
        let c = t.computed(find(&d, "p"));
        assert!(matches!(c.clip_path, Some(ClipShape::Circle { .. })));
        assert_eq!(c.clip_geometry_box, Some(ClipGeometryBox::PaddingBox));
        let (d1, t1) = style("<p>x</p>", "p { clip-path: margin-box circle(50%) }");
        let c1 = t1.computed(find(&d1, "p"));
        assert!(matches!(c1.clip_path, Some(ClipShape::Circle { .. })));
        assert_eq!(c1.clip_geometry_box, Some(ClipGeometryBox::MarginBox));
        // box-only.
        let (d2, t2) = style("<p>x</p>", "p { clip-path: content-box }");
        let c2 = t2.computed(find(&d2, "p"));
        assert!(c2.clip_path.is_none());
        assert_eq!(c2.clip_geometry_box, Some(ClipGeometryBox::ContentBox));
        // shape only → no geometry-box (default border-box).
        let (d3, t3) = style("<p>x</p>", "p { clip-path: circle(50%) }");
        let c3 = t3.computed(find(&d3, "p"));
        assert!(matches!(c3.clip_path, Some(ClipShape::Circle { .. })));
        assert_eq!(c3.clip_geometry_box, None);
        // none clears both.
        let (d4, t4) = style(
            "<p>x</p>",
            "p { clip-path: circle(50%) padding-box; clip-path: none }",
        );
        let c4 = t4.computed(find(&d4, "p"));
        assert!(c4.clip_path.is_none());
        assert_eq!(c4.clip_geometry_box, None);
    }

    // --- E70-M1: clip-path: path() ---

    #[test]
    fn clip_path_path_parse() {
        use computed::ClipShape;
        let (d, t) = style("<p>x</p>", "p { clip-path: path('M0,0 L100,0 L50,100 Z') }");
        match &t.computed(find(&d, "p")).clip_path {
            Some(ClipShape::Path(data)) => assert_eq!(data, "M0,0 L100,0 L50,100 Z"),
            other => panic!("got {other:?}"),
        }
        // Leading fill-rule keyword (+ comma) is stripped.
        let (d2, t2) = style("<p>x</p>", "p { clip-path: path(evenodd, 'M0 0 Z') }");
        match &t2.computed(find(&d2, "p")).clip_path {
            Some(ClipShape::EvenOdd(shape)) => assert_eq!(**shape, ClipShape::Path("M0 0 Z".into())),
            other => panic!("got {other:?}"),
        }
    }

    // --- E70-M3: clip-path: rect() / xywh() ---

    #[test]
    fn clip_path_rectangles() {
        use computed::ClipShape;
        use LengthPct::{Calc, Percent, Px};
        let clip = |v: &str| {
            let (d, t) = style("<p>x</p>", &format!("p {{ font-size:10px; clip-path: {v} }}"));
            match t.computed(find(&d, "p")).clip_path.clone() {
                Some(ClipShape::Inset { top, right, bottom, left, round }) => {
                    ([top, right, bottom, left], round.map(|r| r.px))
                }
                other => panic!("got {other:?}"),
            }
        };
        let from_end = |px| Calc { px, percent: 100.0 };
        assert_eq!(clip("rect(10px 90px 5em 10%)").0, [Px(10.0), from_end(-90.0), from_end(-50.0), Percent(10.0)]);
        assert_eq!(clip("rect(auto 90px auto 10px)").0, [Px(0.0), from_end(-90.0), Px(0.0), Px(10.0)]);
        let xywh = [Px(20.0), from_end(-90.0), from_end(-60.0), Px(10.0)];
        assert_eq!(clip("xywh(10px 20px 80px 40px round 4px)"), (xywh, Some([4.0; 4])));
        assert_eq!(clip("inset(1px 2px round 3px 5px)"), ([Px(1.0), Px(2.0), Px(1.0), Px(2.0)], Some([3.0, 5.0, 3.0, 5.0])));
    }

    // --- E65-M1: shape-outside ---

    #[test]
    fn shape_outside_parses() {
        use computed::{ClipGeometryBox, ClipShape, ShapeOutside};
        let (d, t) = style("<p>x</p>", "p { shape-outside: circle(50%) }");
        match &t.computed(find(&d, "p")).shape_outside {
            Some(b) => assert!(matches!(**b, ShapeOutside::Shape(ClipShape::Circle { .. }, ClipGeometryBox::MarginBox))),
            None => panic!("expected Some(Box<Circle>)"),
        }
        let (d2, t2) = style("<p>x</p>", "p { shape-outside: none }");
        assert!(t2.computed(find(&d2, "p")).shape_outside.is_none());
    }

    #[test]
    fn shape_margin_parses() {
        use computed::LengthPct;
        let (d, t) = style("<p>x</p>", "p { shape-margin: 10px }");
        assert_eq!(t.computed(find(&d, "p")).shape_margin, LengthPct::Px(10.0));
        let (d2, t2) = style("<p>x</p>", "p { color: red }");
        assert_eq!(t2.computed(find(&d2, "p")).shape_margin, LengthPct::Px(0.0));
    }

    // --- E30-M2: @property initial-value fallback ---

    #[test]
    fn property_initial_value_fallback() {
        // var(--c) with no declared --c falls back to the @property initial.
        let css = "@property --c { syntax: \"<color>\"; inherits: false; initial-value: red } \
                   p { color: var(--c) }";
        let (d, t) = style("<p>x</p>", css);
        assert_eq!(t.computed(find(&d, "p")).color, red());
        // E151-M6: without an initial value the fallback of `var()` counts, and
        // `inherits: false` starts anew in a child.
        let css = "@property --a { syntax: \"*\"; inherits: false }\
                   div { --a: blue; --b: red } p, div { color: var(--a, var(--b, lime)) }";
        let (d, t) = style("<div><p>x</p></div>", css);
        assert_eq!(t.computed(find(&d, "p")).color, red());
        assert_eq!(t.computed(find(&d, "div")).color, Rgba { r: 0, g: 0, b: 255, a: 255 });
        // (An empty one is a value.)
        let css = "@property --e { syntax: \"*\"; inherits: false; initial-value: ; }\
                   p { --f: var(--e) red; color: var(--f, blue) }";
        let (d, t) = style("<p>x</p>", css);
        assert_eq!(t.computed(find(&d, "p")).color, red());
        // A real --c declaration overrides the initial.
        let css2 = "@property --c { syntax: \"<color>\"; inherits: false; initial-value: red } \
                    p { --c: blue; color: var(--c) }";
        let (d2, t2) = style("<p>x</p>", css2);
        assert_eq!(
            t2.computed(find(&d2, "p")).color,
            Rgba { r: 0, g: 0, b: 255, a: 255 }
        );
    }

    // --- E28-M3: nested @media ---

    #[test]
    fn nested_media_applies_conditionally() {
        let css = ".card { color: green; @media (width >= 400px) { color: red } }";
        // Wide viewport → nested @media wins.
        let (d, t) = style_vp("<div class=card>x</div>", css, Viewport::from_width(800.0));
        assert_eq!(t.computed(find_class(&d, "card")).color, red());
        // Narrow viewport → only the base color.
        let (d2, t2) = style_vp("<div class=card>x</div>", css, Viewport::from_width(300.0));
        assert_eq!(t2.computed(find_class(&d2, "card")).color, green());
    }

    // --- E27-M3: dimensional media features ---

    #[test]
    fn min_aspect_ratio_matches_landscape() {
        let css = "@media (min-aspect-ratio: 1/1) { p { color: red } }";
        // 800×600 is landscape (4:3 > 1) → match.
        let (d, t) = style_vp("<p>x</p>", css, Viewport::from_width(800.0));
        assert_eq!(t.computed(find(&d, "p")).color, red());
        // A portrait viewport → no match.
        let mut vp = Viewport::from_width(400.0);
        vp.height = 800.0;
        let (d2, t2) = style_vp("<p>x</p>", css, vp);
        assert_eq!(t2.computed(find(&d2, "p")).color, black());
    }

    #[test]
    fn min_resolution_matches_dpr() {
        let css = "@media (min-resolution: 2dppx) { p { color: red } }";
        // Default dpr 1 → no match.
        let (d, t) = style_vp("<p>x</p>", css, Viewport::from_width(800.0));
        assert_eq!(t.computed(find(&d, "p")).color, black());
        let mut vp = Viewport::from_width(800.0);
        vp.prefs.dpr = 2.0;
        let (d2, t2) = style_vp("<p>x</p>", css, vp);
        assert_eq!(t2.computed(find(&d2, "p")).color, red());
    }

    // --- E27-M2: user-preference media features ---

    #[test]
    fn prefers_color_scheme_matches_request() {
        let css = "@media (prefers-color-scheme: dark) { p { color: red } }";
        // Default is light → no match.
        let (d, t) = style_vp("<p>x</p>", css, Viewport::from_width(800.0));
        assert_eq!(t.computed(find(&d, "p")).color, black());
        // Request dark → match.
        let mut vp = Viewport::from_width(800.0);
        vp.prefs.color_scheme = ColorScheme::Dark;
        let (d2, t2) = style_vp("<p>x</p>", css, vp);
        assert_eq!(t2.computed(find(&d2, "p")).color, red());
    }

    #[test]
    fn pointer_coarse_does_not_match_default_fine() {
        let css = "@media (pointer: coarse) { p { color: red } }";
        let (d, t) = style_vp("<p>x</p>", css, Viewport::from_width(800.0));
        assert_eq!(t.computed(find(&d, "p")).color, black());
        let mut vp = Viewport::from_width(800.0);
        vp.prefs.pointer = PointerKind::Coarse;
        let (d2, t2) = style_vp("<p>x</p>", css, vp);
        assert_eq!(t2.computed(find(&d2, "p")).color, red());
    }

    // --- E25-M1: container queries + cq units ---

    fn container_sizes(pairs: &[(NodeId, (f32, f32))]) -> HashMap<NodeId, (f32, f32)> {
        pairs.iter().copied().collect()
    }

    #[test]
    fn container_query_min_width_gates_on_size() {
        let html = "<div class=card><p class=title>x</p></div>";
        let css = ".card{container-type:inline-size} \
                   @container (min-width:400px){ .title{color:red} }";
        let doc = parse(html);
        let card = find_class(&doc, "card");
        // Wide container → the rule applies.
        let wide = container_sizes(&[(card, (500.0, 100.0))]);
        let t = style_tree_containers(
            &doc,
            &[parse_stylesheet(css)],
            Viewport::from_width(800.0),
            wide,
        );
        assert_eq!(t.computed(find(&doc, "p")).color, red());
        // Narrow container → it does not.
        let narrow = container_sizes(&[(card, (300.0, 100.0))]);
        let t2 = style_tree_containers(
            &doc,
            &[parse_stylesheet(css)],
            Viewport::from_width(800.0),
            narrow,
        );
        assert_eq!(t2.computed(find(&doc, "p")).color, black());
    }

    #[test]
    fn cqw_unit_resolves_against_container() {
        let html = "<div class=card><p class=title>x</p></div>";
        let css = ".card{container-type:inline-size} .title{width:50cqw}";
        let doc = parse(html);
        let card = find_class(&doc, "card");
        let sizes = container_sizes(&[(card, (400.0, 100.0))]);
        let t = style_tree_containers(
            &doc,
            &[parse_stylesheet(css)],
            Viewport::from_width(800.0),
            sizes,
        );
        assert_eq!(t.computed(find(&doc, "p")).width, Length::Px(200.0));
    }

    #[test]
    fn named_container_only_matches_its_name() {
        let html = "<div class=card><p class=title>x</p></div>";
        // Query targets `sidebar`, but the container is unnamed → no match.
        let css = ".card{container-type:inline-size} \
                   @container sidebar (min-width:100px){ .title{color:red} }";
        let doc = parse(html);
        let card = find_class(&doc, "card");
        let sizes = container_sizes(&[(card, (500.0, 100.0))]);
        let t = style_tree_containers(
            &doc,
            &[parse_stylesheet(css)],
            Viewport::from_width(800.0),
            sizes,
        );
        assert_eq!(t.computed(find(&doc, "p")).color, black());
    }

    /// E151-M21: ranges, `em`, `calc()`, `not`, and a container further up by its name.
    #[test]
    fn container_conditions_are_those_of_media() {
        let html = "<div class=page><div class=card><p>x</p></div></div>";
        let doc = parse(html);
        let sizes = container_sizes(&[
            (find_class(&doc, "page"), (900.0, 100.0)),
            (find_class(&doc, "card"), (400.0, 100.0)),
        ]);
        let holds = |condition: &str| {
            let css = format!(
                ".page{{container:main-page/inline-size}} .card{{container-type:inline-size}}\
                 @container {condition} {{ p{{color:red}} }}"
            );
            let vp = Viewport::from_width(1200.0);
            let t = style_tree_containers(&doc, &[parse_stylesheet(&css)], vp, sizes.clone());
            t.computed(find(&doc, "p")).color == red()
        };
        for q in [
            "(width >= 25rem)", "(300px < inline-size <= 400px)", "main-page (min-width: 56.25em)",
            "(min-width: calc(20em + 10px)) and (max-width: 500px)", "not (width > 400px)",
            "main-page",
        ] {
            assert!(holds(q), "{q}");
        }
        for q in [
            "(width > 25rem)", "main-page (width > 900px)", "other (width > 1px)",
            "(height < 10px)", "style(--a: b)",
        ] {
            assert!(!holds(q), "{q}");
        }
    }

    #[test]
    fn a_vertical_container_has_its_height_for_inline_size() {
        let doc = parse("<div><p>x</p></div>");
        let sizes = container_sizes(&[(find(&doc, "div"), (200.0, 100.0))]);
        for (q, holds) in [("inline-size > 120px", false), ("block-size > 120px", true)] {
            let css = "div{container-type:size;writing-mode:vertical-lr}";
            let css = format!("{css} p{{ @container ({q}) {{ color:red }} }}");
            let vp = Viewport::from_width(800.0);
            let t = style_tree_containers(&doc, &[parse_stylesheet(&css)], vp, sizes.clone());
            assert_eq!(t.computed(find(&doc, "p")).color == red(), holds, "{q}");
        }
    }

    /// E204-M2, -M3, -M4: which container a condition or a unit is about, `style()`, and
    /// the pseudo-elements of a container.
    #[test]
    fn containers_are_found_by_what_is_asked_of_them() {
        let doc = parse("<section><div><p>x</p></div></section>");
        let (outer, inner, p) = (find(&doc, "section"), find(&doc, "div"), find(&doc, "p"));
        let sizes = container_sizes(&[(outer, (400.0, 200.0)), (inner, (100.0, 50.0))]);
        let vp = Viewport::from_width(800.0);
        let base = "section{container:a b/size;--x:3px;font-size:20px} div{container:B/inline-size;--y:var(--x)}";
        let styled = |css: &str| {
            let sheet = parse_stylesheet(&format!("{base} {css}"));
            style_tree_containers(&doc, &[sheet], vp, sizes.clone())
        };
        for (q, holds) in [
            ("(width: 100px)", true),
            ("(height: 200px)", true), // of the outer one: the inner one has no height
            ("(width: 100px) and (height: 200px)", false),
            ("a (width: 400px)", true),
            ("b (width: 400px)", true), // names are case-sensitive
            ("B", true),
            ("c", false),
            ("c, B", true),
            ("a (width: 20em)", true),
            ("a (width: 100cqw)", false),
            ("a (width: calc(var(--x) + 397px))", true),
            ("a (aspect-ratio: 2 / 1) and (orientation: landscape)", true),
            ("(width: 100px) or (x: 1)", false),
            ("not (color)", false),
            ("style(--x: 3px)", true),
            ("style(--y: 3px) and (width < 101px)", true),
            ("style(not (--z))", true),
            ("style(1px < --x <= 3px)", true),
            ("style(--z > 1px)", false),
        ] {
            let t = styled(&format!("@container {q} {{ p {{ color: red }} }}"));
            assert_eq!(t.computed(p).color == red(), holds, "{q}");
        }
        let t = styled("p{width:10cqw;height:10cqh} @container (width: 100px) { div::before { content: 'a' } } section{width:10cqw}");
        assert_eq!((&t.computed(p).width, &t.computed(p).height), (&Length::Px(10.0), &Length::Px(20.0)));
        assert_eq!(t.computed(outer).width, Length::Px(80.0)); // of the viewport
        assert!(t.pseudo(inner, PseudoElement::Before).is_some());
    }

    #[test]
    fn no_container_blocks_is_byte_identical() {
        // A page without @container styles the same whether or not sizes pass in.
        let (doc, t) = style("<p>x</p>", "p { width: 10px }");
        let empty = container_sizes(&[]);
        let t2 = style_tree_containers(
            &doc,
            &[parse_stylesheet("p { width: 10px }")],
            Viewport::from_width(800.0),
            empty,
        );
        assert_eq!(t.computed(find(&doc, "p")).width, Length::Px(10.0));
        assert_eq!(t2.computed(find(&doc, "p")).width, Length::Px(10.0));
    }

    // --- E62-M1: @scope (<root>) { rules } ---

    /// E205-M4: to what was before the origin, the layer or the rule.
    #[test]
    fn revert_goes_back_as_far_as_it_says() {
        let doc = starfish_html::parse("<body><h1 id=p style='--i: 1'>1</h1>");
        let p = (0..doc.node_count()).map(NodeId::from_index).find(|&n| doc.get_attribute(n, "id") == Some("p")).unwrap();
        let of = |css: &str| {
            let tree = style_tree(&doc, &[parse_stylesheet(css)]);
            let s = tree.get(p).unwrap();
            (s.z_index.unwrap_or(0), s.font_size)
        };
        let cases = [
            ("@layer { h1 { z-index: 1 } } @layer { h1 { z-index: 2 } #p { z-index: revert-layer } }", (1, 32.0)),
            ("h1 { z-index: 1 } #p { z-index: 2; z-index: revert-rule }", (1, 32.0)),
            ("h1 { z-index: 1 } #p { z-index: revert }", (0, 32.0)),
            ("@layer { h1 { z-index: 1; font-size: 9px } } h1 { z-index: 2; font-size: 8px; all: revert-layer }", (1, 9.0)),
            ("h1 { font-size: 9px } #p { all: revert }", (0, 32.0)),
            ("h1 { z-index: 1 } #p { z-index: var(--none, revert-rule) }", (1, 32.0)),
            ("h1 { --a: 1 } #p { --a: 2; --a: revert-rule; z-index: var(--a) }", (1, 32.0)),
            ("h1 { --a: 1 } #p { --a: var(--none, revert-rule); z-index: var(--a) }", (1, 32.0)),
            // An important one as well: the later layers are not what is before it.
            ("@layer { h1 { z-index: 1 } } @layer { h1 { z-index: 2; z-index: revert-layer !important } } @layer { h1 { z-index: 3 !important } }", (1, 32.0)),
            // The size of `monospace` is another.
            ("@layer { h1 { font: 1em monospace } } h1 { all: revert-layer }", (0, 13.0)),
            // Layers in a style rule.
            ("#p { @layer { z-index: 1 } @layer { z-index: revert-layer } }", (1, 32.0)),
            ("body { h1 { @layer b { z-index: 1 } } } @layer a { h1 { z-index: 2 } } h1 { @layer b { z-index: 3 } }", (2, 32.0)),
            ("#p { @layer { --a: 1 } @layer { --a: revert-layer } z-index: var(--a) }", (1, 32.0)),
            // One to another.
            ("@layer { h1 { z-index: 1 } } @layer { h1 { z-index: 2; z-index: revert-layer } } h1 { z-index: revert-rule }", (1, 32.0)),
        ];
        for (css, want) in cases {
            assert_eq!(of(css), want, "{css}");
        }
    }

    /// E205: rules in a `@scope` or a `@container` count where they are in the sheet, in
    /// their layer, and those of the nearest root first.
    #[test]
    fn scoped_rules_have_their_place_in_the_cascade() {
        let doc = starfish_html::parse(
            "<body><div class=a id=a><p id=p class=x>1</p><div class=b><p id=q class=x>2</p><s></s></div></div>\
             <p id=o class=x>3</p>",
        );
        let nodes = || (0..doc.node_count()).map(NodeId::from_index);
        let id = |id: &str| nodes().find(|&n| doc.get_attribute(n, "id") == Some(id)).unwrap();
        let of = |css: &str, owner: Option<NodeId>| {
            let sheet = parse_stylesheet(css);
            sheet.owner.set(owner.map(NodeId::index));
            let tree = style_tree(&doc, &[sheet]);
            ["a", "p", "q", "o"].map(|n| tree.get(id(n)).unwrap().z_index.unwrap_or(0))
        };
        let cases = [
            // A later rule wins, but not one with a farther root.
            ("@scope (.a) { .x { z-index: 1 } } .x { z-index: 2 }", [0, 1, 1, 2]),
            ("@scope (.b) { .x { z-index: 1 } } @scope (.a) { .x { z-index: 2 } }", [0, 2, 1, 0]),
            ("@scope (.a) { .x { z-index: 1 } } p.x { z-index: 2 }", [0, 2, 2, 2]),
            ("@layer l { @scope (.a) { .x { z-index: 1 } } } * { z-index: 2 }", [2, 2, 2, 2]),
            // What is right in it is of the root, which `*` is not about.
            ("@scope (.a) to (.b) { z-index: 1; * { z-index: 2 } }", [1, 2, 0, 0]),
            ("@scope (.a) { @scope (.b) { & .x { z-index: 1 } } > .x { z-index: 2 } }", [0, 2, 1, 0]),
            (".a { @scope (.b) { .x { z-index: 1 } } }", [0, 0, 1, 0]),
            ("@scope (.a) { @media (width > 1px) { :scope { z-index: 1 } } }", [1, 0, 0, 0]),
            ("@scope (.a) { @scope (> .x) { :scope { z-index: 1 } } }", [0, 1, 0, 0]),
            ("@scope (.a) to (:scope) { .x { z-index: 1 } } @scope (.a, .b) to (.b) { .x { z-index: 2 } }", [0, 2, 2, 0]),
            ("@container style(--n) { .x { z-index: 1 } } .x { z-index: 2 } :root { --n: 1 }", [0, 2, 2, 2]),
        ];
        for (css, want) in cases {
            assert_eq!(of(css, None), want, "{css}");
        }
        // Many in each other take no longer than as many beside each other.
        let deep = "@scope (body, div) {".repeat(40) + ".x { z-index: 1 }" + &"}".repeat(40);
        assert_eq!(of(&deep, None), [0, 1, 1, 1]);
        // Without a prelude it begins around the element the sheet is of.
        let s = doc.children(doc.parent(id("q")).unwrap())[1];
        let css = "@scope { .x { z-index: 1 } }";
        assert_eq!((of(css, Some(s)), of(css, None)), ([0, 0, 1, 0], [0, 1, 1, 1]));
    }

    #[test]
    fn scope_styles_descendants_of_root_only() {
        // A `@scope (.card) { p { color:red } }` colors the `<p>` inside `.card`
        // (a descendant of the scope root) but not the `<p>` outside it.
        let html = "<div class=card><p id=in>in</p></div><p id=out>out</p>";
        let css = "@scope (.card) { p { color: red } }";
        let (doc, t) = style(html, css);
        assert_eq!(t.computed(find_id(&doc, "in")).color, red());
        assert_eq!(t.computed(find_id(&doc, "out")).color, black());
    }

    #[test]
    fn scope_root_itself_is_in_scope() {
        // E205-M1: but for `:scope`, a selector is about what is in it.
        let html = "<div class=card id=c>x</div>";
        let css = "@scope (.card) { .card { color: blue } .card:scope { color: red } }";
        let (doc, t) = style(html, css);
        assert_eq!(t.computed(find_id(&doc, "c")).color, red());
    }

    // --- E62-M2: @scope (<root>) to (<limit>) { rules } ---

    #[test]
    fn scope_to_limit_bounds_the_subtree() {
        // `@scope (.card) to (.content)` styles `<p>`s between `.card` and the
        // `.content` boundary, but not inside (at/below) `.content`. The
        // `.content` element itself is out of scope (limit is exclusive).
        let html = "<div class=card><p id=a>A</p>\
                    <div class=content id=lim><p id=b>B</p></div></div>";
        let css = "@scope (.card) to (.content) { p { color: red } }";
        let (doc, t) = style(html, css);
        // <p id=a>: descendant of root, no limit crossed → in scope.
        assert_eq!(t.computed(find_id(&doc, "a")).color, red());
        // <p id=b>: inside `.content` (past the limit) → out of scope.
        assert_eq!(t.computed(find_id(&doc, "b")).color, black());
    }

    #[test]
    fn scope_limit_element_itself_is_out() {
        // The limit element matches the inner rule but is itself excluded
        // (limit is exclusive). Uses non-inherited `background-color` so the
        // limit element's exclusion is observable independent of inheritance.
        let html = "<div class=card id=c><div class=content id=lim>x</div></div>";
        let css = "@scope (.card) to (.content) { div, :scope { background-color: red } }";
        let (doc, t) = style(html, css);
        // The root `.card` is in scope → gets the background.
        assert_eq!(t.computed(find_id(&doc, "c")).background_color, red());
        // The limit `.content` is out of scope → no background (transparent).
        let transparent = Rgba {
            r: 0,
            g: 0,
            b: 0,
            a: 0,
        };
        assert_eq!(
            t.computed(find_id(&doc, "lim")).background_color,
            transparent
        );
    }

    #[test]
    fn no_scope_block_is_byte_identical() {
        // A page without @scope styles exactly as before (empty scope_blocks →
        // the cascade's new loop is skipped).
        let (doc, t) = style("<p>x</p>", "p { color: red }");
        assert_eq!(t.computed(find(&doc, "p")).color, red());
    }

    // --- E62-M3: :scope / & in scoped rules + bare @scope ---

    #[test]
    fn scope_pseudo_targets_the_scope_root() {
        // `@scope (.card) { :scope { … } }` styles the `.card` scope root itself,
        // not its descendants. Non-inherited `background-color` makes the target
        // unambiguous (descendants must stay transparent).
        let html = "<div class=card id=c><p id=p>x</p></div>";
        let css = "@scope (.card) { :scope { background-color: red } }";
        let (doc, t) = style(html, css);
        assert_eq!(t.computed(find_id(&doc, "c")).background_color, red());
        let transparent = Rgba {
            r: 0,
            g: 0,
            b: 0,
            a: 0,
        };
        assert_eq!(t.computed(find_id(&doc, "p")).background_color, transparent);
    }

    #[test]
    fn scope_pseudo_descendant_styles_scoped_descendants() {
        // `:scope p` styles `<p>` descendants of the scope root (the `:scope`
        // part is satisfied by scope membership). The `<p>` outside `.card` is
        // out of scope and unaffected.
        let html = "<div class=card><p id=in>in</p></div><p id=out>out</p>";
        let css = "@scope (.card) { :scope p { color: red } }";
        let (doc, t) = style(html, css);
        assert_eq!(t.computed(find_id(&doc, "in")).color, red());
        assert_eq!(t.computed(find_id(&doc, "out")).color, black());
    }

    #[test]
    fn nesting_amp_descendant_behaves_like_scope() {
        // `& p` inside a scope block behaves like `:scope p` (the `&` refers to
        // the scope root).
        let html = "<div class=card><p id=in>in</p></div><p id=out>out</p>";
        let css = "@scope (.card) { & p { color: red } }";
        let (doc, t) = style(html, css);
        assert_eq!(t.computed(find_id(&doc, "in")).color, red());
        assert_eq!(t.computed(find_id(&doc, "out")).color, black());
    }

    #[test]
    fn nesting_amp_alone_targets_the_scope_root() {
        // A bare `&` targets the scope root itself (like `:scope`).
        let html = "<div class=card id=c><p id=p>x</p></div>";
        let css = "@scope (.card) { & { background-color: red } }";
        let (doc, t) = style(html, css);
        assert_eq!(t.computed(find_id(&doc, "c")).background_color, red());
    }

    #[test]
    fn bare_scope_scopes_to_document_root() {
        // A prelude-less `@scope { p { … } }` scopes to `:root` (MVP), so every
        // `<p>` in the document is styled.
        let html = "<div><p id=a>A</p></div><p id=b>B</p>";
        let css = "@scope { p { color: red } }";
        let (doc, t) = style(html, css);
        assert_eq!(t.computed(find_id(&doc, "a")).color, red());
        assert_eq!(t.computed(find_id(&doc, "b")).color, red());
    }

    // --- E25-M2: logical properties ---

    #[test]
    fn margin_inline_maps_horizontal_ltr() {
        let (doc, t) = style("<p>x</p>", "p { margin-inline: 10px 20px }");
        let p = t.computed(find(&doc, "p"));
        assert_eq!(p.margin_left, Length::Px(10.0));
        assert_eq!(p.margin_right, Length::Px(20.0));
        // margin-inline doesn't touch the block axis (UA p keeps top = 16px).
        assert_eq!(p.margin_top, Length::Px(16.0));
    }

    #[test]
    fn margin_inline_maps_to_block_in_vertical() {
        // vertical-rl: inline axis runs vertically → start=top, end=bottom.
        let (doc, t) = style(
            "<p>x</p>",
            "p { writing-mode: vertical-rl; margin-inline: 10px 20px }",
        );
        let p = t.computed(find(&doc, "p"));
        assert_eq!(p.margin_top, Length::Px(10.0));
        assert_eq!(p.margin_bottom, Length::Px(20.0));
    }

    #[test]
    fn inline_start_flips_under_rtl() {
        let (doc, t) = style(
            "<p>x</p>",
            "p { direction: rtl; padding-inline-start: 5px }",
        );
        // RTL inline-start is the right side.
        assert_eq!(t.computed(find(&doc, "p")).padding_right, Length::Px(5.0));
    }

    #[test]
    fn inline_size_maps_to_width_or_height() {
        let (doc, t) = style("<p>x</p>", "p { inline-size: 200px }");
        assert_eq!(t.computed(find(&doc, "p")).width, Length::Px(200.0));
        let (doc2, t2) = style(
            "<p>x</p>",
            "p { writing-mode: vertical-rl; inline-size: 200px }",
        );
        assert_eq!(t2.computed(find(&doc2, "p")).height, Length::Px(200.0));
    }

    #[test]
    fn inset_block_maps_top_bottom() {
        let (doc, t) = style("<p>x</p>", "p { inset-block: 3px 7px }");
        let p = t.computed(find(&doc, "p"));
        assert_eq!(p.top, Length::Px(3.0));
        assert_eq!(p.bottom, Length::Px(7.0));
    }

    // --- E25-M3: place-* shorthands ---

    #[test]
    fn place_items_sets_both_axes() {
        use computed::AlignItems;
        let (doc, t) = style("<p>x</p>", "p { place-items: center }");
        let p = t.computed(find(&doc, "p"));
        assert_eq!(p.align_items, AlignItems::Center);
        assert_eq!(p.justify_items, AlignItems::Center);
    }

    #[test]
    fn place_content_two_values() {
        use computed::JustifyContent;
        let (doc, t) = style("<p>x</p>", "p { place-content: space-between center }");
        let p = t.computed(find(&doc, "p"));
        assert_eq!(p.align_content, JustifyContent::SpaceBetween);
        assert_eq!(p.justify_content, JustifyContent::Center);
    }

    #[test]
    fn place_self_single_value_both() {
        use computed::AlignSelf;
        let (doc, t) = style("<p>x</p>", "p { place-self: end }");
        let p = t.computed(find(&doc, "p"));
        assert_eq!(p.align_self, AlignSelf::End);
        assert_eq!(p.justify_self, AlignSelf::End);
    }

    // --- E13-M1: box-sizing + min/max parsing ---

    #[test]
    fn box_sizing_parses() {
        use crate::computed::BoxSizing;
        let (doc, t) = style("<p>x</p>", "p { box-sizing: border-box }");
        assert_eq!(t.computed(find(&doc, "p")).box_sizing, BoxSizing::BorderBox);
        let (doc2, t2) = style("<p>x</p>", "p { box-sizing: content-box }");
        assert_eq!(
            t2.computed(find(&doc2, "p")).box_sizing,
            BoxSizing::ContentBox
        );
        // initial / unknown keyword → ContentBox unchanged.
        let (doc3, t3) = style("<p>x</p>", "p { box-sizing: bogus }");
        assert_eq!(
            t3.computed(find(&doc3, "p")).box_sizing,
            BoxSizing::ContentBox
        );
    }

    #[test]
    fn min_max_size_parses() {
        let (doc, t) = style(
            "<p>x</p>",
            "p { min-width: 50px; max-width: 200px; min-height: 10px; max-height: 80% }",
        );
        let p = t.computed(find(&doc, "p"));
        assert_eq!(p.min_width, Length::Px(50.0));
        assert_eq!(p.max_width, Length::Px(200.0));
        assert_eq!(p.min_height, Length::Px(10.0));
        assert_eq!(p.max_height, Length::Percent(80.0));
    }

    #[test]
    fn max_size_none_and_auto_sentinels() {
        // `none` is the "no maximum" sentinel = Auto; explicit `auto` on max-* is
        // invalid and leaves the initial Auto.
        let (doc, t) = style("<p>x</p>", "p { max-width: none; max-height: auto }");
        let p = t.computed(find(&doc, "p"));
        assert_eq!(p.max_width, Length::Auto);
        assert_eq!(p.max_height, Length::Auto);
        // min-* default is Auto (means 0).
        assert_eq!(p.min_width, Length::Auto);
    }

    #[test]
    fn border_shorthand() {
        let (doc, t) = style("<p>x</p>", "p { border: 2px solid red }");
        let p = t.computed(find(&doc, "p"));
        assert_eq!(p.border_top_width, 2.0);
        assert_eq!(p.border_left_width, 2.0);
        assert_eq!(p.border_style, [BorderStyle::Solid; 4]);
        assert_eq!(p.border_color, [red(); 4]);
    }

    // --- E87-M2: per-side borders ---

    fn border_widths(s: &ComputedStyle) -> [f32; 4] {
        [
            s.border_top_width,
            s.border_right_width,
            s.border_bottom_width,
            s.border_left_width,
        ]
    }

    #[test]
    fn border_side_shorthand_sets_only_that_side() {
        let (doc, t) = style("<p>x</p>", "p { border-top: 4px solid red }");
        let p = t.computed(find(&doc, "p"));
        assert_eq!(border_widths(p), [4.0, 0.0, 0.0, 0.0]);
        assert_eq!(p.border_style[0], BorderStyle::Solid);
        assert_eq!(p.border_style[1..], [BorderStyle::None; 3]);
        assert_eq!(p.border_color[0], red());
    }

    #[test]
    fn border_style_none_side_has_no_width() {
        let css = "p { border-width: 2px; border-style: solid none }";
        let (doc, t) = style("<p>x</p>", css);
        assert_eq!(
            border_widths(t.computed(find(&doc, "p"))),
            [2.0, 0.0, 2.0, 0.0]
        );
    }

    #[test]
    fn border_side_values_and_longhands() {
        let css = "p { color: red; border: 1px solid; border-color: red green blue black; \
                   border-bottom-style: dashed; border-left-width: thick }";
        let (doc, t) = style("<p>x</p>", css);
        let p = t.computed(find(&doc, "p"));
        assert_eq!(p.border_color, [red(), green(), blue(), black()]);
        assert_eq!(p.border_style[2], BorderStyle::Dashed);
        assert_eq!(border_widths(p), [1.0, 1.0, 1.0, 5.0]);
    }

    #[test]
    fn border_side_shorthand_resets_omitted_parts() {
        // Omitted width → medium (3px), omitted color → currentColor.
        let css = "p { color: red; border: 2px dashed blue; border-left: solid }";
        let (doc, t) = style("<p>x</p>", css);
        let p = t.computed(find(&doc, "p"));
        assert_eq!(border_widths(p), [2.0, 2.0, 2.0, 3.0]);
        assert_eq!(p.border_style[3], BorderStyle::Solid);
        assert_eq!(p.border_color, [blue(), blue(), blue(), red()]);
    }

    #[test]
    fn logical_borders_map_to_physical_sides() {
        let css = "p { border-block: 1px solid red; border-inline-start: 2px dotted blue; \
                   border-inline-end-width: 5px; border-inline-end-style: double }";
        let (doc, t) = style("<p>x</p>", css);
        let p = t.computed(find(&doc, "p"));
        assert_eq!(border_widths(p), [1.0, 5.0, 1.0, 2.0]);
        let (solid, double) = (BorderStyle::Solid, BorderStyle::Double);
        assert_eq!(p.border_style, [solid, double, solid, BorderStyle::Dotted]);
        assert_eq!(p.border_color[3], blue());
        // Two values: start, end.
        let css = "p { border-inline-style: solid; border-inline-color: red blue }";
        let (doc, t) = style("<p>x</p>", css);
        let p = t.computed(find(&doc, "p"));
        assert_eq!((p.border_color[3], p.border_color[1]), (red(), blue()));
    }

    #[test]
    fn border_side_longhands_take_css_wide_keywords() {
        let css = "div { color: blue; border-left: 3px solid red } \
                   p { color: green; border-left-style: solid; border-left-color: inherit; \
                   border-left-width: inherit; border-top: 2px solid blue; \
                   border-top-color: initial }";
        let (doc, t) = style("<div><p>x</p></div>", css);
        let p = t.computed(find(&doc, "p"));
        assert_eq!(p.border_left_width, 3.0);
        // Inherited left color; the initial top color is currentColor.
        assert_eq!(p.border_color, [green(), green(), green(), red()]);
    }

    #[test]
    fn font_weight_values() {
        let (doc, t) = style("<p>x</p>", "p { font-weight: bold }");
        assert_eq!(t.computed(find(&doc, "p")).font_weight, FontWeight(700));
        let (doc2, t2) = style("<p>x</p>", "p { font-weight: 300 }");
        assert_eq!(t2.computed(find(&doc2, "p")).font_weight, FontWeight(300));
    }

    #[test]
    fn line_height_forms() {
        let (doc, t) = style("<p>x</p>", "p { line-height: 1.5 }");
        assert_eq!(
            t.computed(find(&doc, "p")).line_height,
            LineHeight::Number(1.5)
        );
        let (doc2, t2) = style("<p>x</p>", "p { line-height: 20px }");
        assert_eq!(
            t2.computed(find(&doc2, "p")).line_height,
            LineHeight::Px(20.0)
        );
        let (doc3, t3) = style("<p>x</p>", "p { line-height: normal }");
        assert_eq!(
            t3.computed(find(&doc3, "p")).line_height,
            LineHeight::Normal
        );
    }

    #[test]
    fn font_family_list() {
        let (doc, t) = style(
            "<p>x</p>",
            "p { font-family: \"Helvetica Neue\", Arial, sans-serif }",
        );
        assert_eq!(
            t.computed(find(&doc, "p")).font_family,
            vec!["Helvetica Neue", "Arial", "sans-serif"]
        );
    }

    #[test]
    fn font_style_values() {
        let (doc, t) = style("<p>x</p>", "p { font-style: italic }");
        assert_eq!(t.computed(find(&doc, "p")).font_style, FontStyle::Italic);
        let (doc2, t2) = style("<p>x</p>", "p { font-style: oblique }");
        assert_eq!(t2.computed(find(&doc2, "p")).font_style, FontStyle::Oblique);
        let (doc3, t3) = style("<p>x</p>", "p { font-style: normal }");
        assert_eq!(t3.computed(find(&doc3, "p")).font_style, FontStyle::Normal);
        // `oblique 14deg` → Oblique (angle ignored).
        let (doc4, t4) = style("<p>x</p>", "p { font-style: oblique 14deg }");
        assert_eq!(t4.computed(find(&doc4, "p")).font_style, FontStyle::Oblique);
    }

    #[test]
    fn font_style_inherited() {
        // a child <span> with no font-style under an italic <p> is Italic.
        let (doc, t) = style("<p>a<span>b</span></p>", "p { font-style: italic }");
        assert_eq!(t.computed(find(&doc, "span")).font_style, FontStyle::Italic);
    }

    #[test]
    fn color_hex_and_transparent_bg() {
        let (doc, t) = style("<p>x</p>", "p { color: #00ff00 }");
        assert_eq!(
            t.computed(find(&doc, "p")).color,
            Rgba {
                r: 0,
                g: 255,
                b: 0,
                a: 255
            }
        );
        let (doc2, t2) = style("<p>x</p>", "p { background-color: transparent }");
        assert_eq!(
            t2.computed(find(&doc2, "p")).background_color,
            Rgba {
                r: 0,
                g: 0,
                b: 0,
                a: 0
            }
        );
    }

    #[test]
    fn unknown_and_bogus_ignored() {
        let (doc, t) = style("<p>x</p>", "p { zoom: 2; width: bogus }");
        // width unchanged from initial Auto; no panic.
        assert_eq!(t.computed(find(&doc, "p")).width, Length::Auto);
    }

    // --- §9.5 UA sheet + smoke ---

    #[test]
    fn ua_display_defaults() {
        let (doc, t) = style("<div><span>hi</span></div>", "");
        assert_eq!(t.computed(find(&doc, "div")).display, Display::Block);
        assert_eq!(t.computed(find(&doc, "span")).display, Display::Inline);
        // both inherit black + 16px.
        assert_eq!(t.computed(find(&doc, "span")).color, black());
        assert_eq!(t.computed(find(&doc, "span")).font_size, 16.0);
    }

    #[test]
    fn ua_dialog_and_hidden() {
        // E36-M2: dialog without `open` and any `[hidden]` element → display:none;
        // an `open` dialog is block.
        let doc = parse(
            "<body><dialog open>o</dialog><dialog>c</dialog>\
             <p hidden>x</p><p>y</p></body>",
        );
        let t = style_tree(&doc, &[]);
        // collect all <dialog> / <p> in document order
        let mut dialogs = Vec::new();
        let mut ps = Vec::new();
        let mut stack = vec![doc.root()];
        let mut order = Vec::new();
        while let Some(n) = stack.pop() {
            order.push(n);
            let mut kids: Vec<_> = doc.children(n);
            kids.reverse();
            stack.extend(kids);
        }
        for n in order {
            match doc.tag_name(n) {
                Some("dialog") => dialogs.push(n),
                Some("p") => ps.push(n),
                _ => {}
            }
        }
        assert_eq!(t.computed(dialogs[0]).display, Display::Block); // open
        assert_eq!(t.computed(dialogs[1]).display, Display::None); // closed
        assert_eq!(t.computed(ps[0]).display, Display::None); // [hidden]
        assert_eq!(t.computed(ps[1]).display, Display::Block); // visible
    }

    #[test]
    fn ua_popover_open_flag() {
        // E36-M3: a [popover] element is display:none until its Document open
        // flag is set, then display:block (via [popover]:popover-open).
        let mut doc = parse("<body><div popover>p</div></body>");
        let div = find(&doc, "div");
        let t = style_tree(&doc, &[]);
        assert_eq!(t.computed(div).display, Display::None); // closed → hidden

        doc.set_popover_open(div, true);
        let t = style_tree(&doc, &[]);
        assert_eq!(t.computed(div).display, Display::Block); // open → block
    }

    #[test]
    fn hover_rule_applies_only_while_hovered() {
        // E77-M2: `a:hover` changes the computed color only when the state is set,
        // and only for the hovered link.
        let mut doc = parse("<body><a id='x' href='#'>x</a><a id='y' href='#'>y</a></body>");
        let sheets = [parse_stylesheet("a { color: black } a:hover { color: red }")];
        let (x, y) = (find_id(&doc, "x"), find_id(&doc, "y"));
        let t = style_tree(&doc, &sheets);
        assert_eq!(t.computed(x).color, black());

        doc.set_interaction(starfish_dom::Interaction { hover: Some(x), ..Default::default() });
        let t = style_tree(&doc, &sheets);
        assert_eq!(t.computed(x).color, red());
        assert_eq!(t.computed(y).color, black());
    }

    #[test]
    fn ua_fieldset_legend_datalist() {
        // E39-M2: fieldset/legend are block; datalist is display:none.
        let doc = parse(
            "<body><fieldset><legend>L</legend>x</fieldset>\
             <datalist><option>o</option></datalist></body>",
        );
        let t = style_tree(&doc, &[]);
        assert_eq!(t.computed(find(&doc, "fieldset")).display, Display::Block);
        assert_eq!(t.computed(find(&doc, "legend")).display, Display::Block);
        assert_eq!(t.computed(find(&doc, "datalist")).display, Display::None);
    }

    #[test]
    fn ua_ruby_rt_rp() {
        // E217-M1: they are parts of a ruby, but not when out of flow or in a grid.
        let doc = parse("<body><ruby>X<rt>ann</rt><rp>(</rp></ruby><rtc></rtc><rb></rb><div><i></i></div></body>");
        let t = style_tree(&doc, &[parse_stylesheet("rtc { float: left } rb { display: ruby block } div { display: grid } i { display: ruby }")]);
        let ruby = t.computed(find(&doc, "ruby"));
        assert_eq!(ruby.display, Display::Inline);
        let rt = t.computed(find(&doc, "rt"));
        let item = find(&doc, "i");
        let shown = |s: &ComputedStyle| computed_text(s, "display").unwrap();
        assert_eq!([ruby, rt, t.computed(find(&doc, "rtc")), t.computed(find(&doc, "rb")), t.computed(item)].map(shown), ["ruby", "ruby-text", "block", "block ruby", "block ruby"]);
        // 50% of the inherited 16px base.
        assert_eq!(rt.font_size, 8.0);
        assert_eq!(t.computed(find(&doc, "rp")).display, Display::None);
    }

    #[test]
    fn ua_head_none() {
        let doc = parse("<html><head><title>t</title></head><body>x</body></html>");
        let t = style_tree(&doc, &[]);
        assert_eq!(t.computed(find(&doc, "head")).display, Display::None);
        if let Some(title) = find_opt(&doc, "title") {
            assert_eq!(t.computed(title).display, Display::None);
        }
    }

    // E63-M1: <template> is inert — UA `template { display: none }` makes it
    // (and its parsed content) compute display:none so it is never laid out.
    #[test]
    fn ua_template_none() {
        let doc = parse("<body><template><p>x</p></template></body>");
        let t = style_tree(&doc, &[]);
        assert_eq!(t.computed(find(&doc, "template")).display, Display::None);
    }

    #[test]
    fn ua_noscript_none() {
        // E63-M3: scripts run, so <noscript> content is not rendered.
        let doc = parse("<body><noscript><p>fallback</p></noscript></body>");
        let t = style_tree(&doc, &[]);
        assert_eq!(t.computed(find(&doc, "noscript")).display, Display::None);
    }

    #[test]
    fn ua_body_margin() {
        let doc = parse("<body>x</body>");
        let t = style_tree(&doc, &[]);
        assert_eq!(t.computed(find(&doc, "body")).margin_top, Length::Px(8.0));
    }

    #[test]
    fn ua_p_margin_with_author_color() {
        let (doc, t) = style("<p>hi</p>", "p { color: blue }");
        let p = t.computed(find(&doc, "p"));
        assert_eq!(p.display, Display::Block);
        // UA margin 16px 0 retained.
        assert_eq!(p.margin_top, Length::Px(16.0));
        assert_eq!(p.margin_left, Length::Px(0.0));
        assert_eq!(p.color, blue());
    }

    #[test]
    fn ua_bold_for_strong() {
        let (doc, t) = style("<strong>x</strong>", "");
        assert_eq!(
            t.computed(find(&doc, "strong")).font_weight,
            FontWeight(700)
        );
    }

    #[test]
    fn text_node_has_no_entry() {
        let (doc, t) = style("<p>hi</p>", "");
        let p = find(&doc, "p");
        let text = doc
            .children(p)
            .into_iter()
            .find(|c| matches!(doc.kind(*c), NodeKind::Text(_)))
            .expect("text node");
        assert!(t.get(text).is_none());
    }

    #[test]
    fn smoke_small_page() {
        let html = "<html><body>\
            <h1 id='title'>Hello</h1>\
            <div class='box'><p>Para</p><ul><li><a href='#'>link</a></li></ul></div>\
            </body></html>";
        let css = "body { font-family: Arial } \
                   .box { background-color: #ff0000; border: 1px solid #0000ff } \
                   p { color: green } a { color: blue }";
        let (doc, t) = style(html, css);

        let h1 = t.computed(find_id(&doc, "title"));
        assert_eq!(h1.display, Display::Block);
        assert_eq!(h1.font_size, 32.0); // UA h1
        assert_eq!(h1.font_weight, FontWeight(700));

        let p = t.computed(find(&doc, "p"));
        assert_eq!(p.color, green());
        assert_eq!(p.display, Display::Block);
        assert_eq!(p.font_family, vec!["Arial"]); // inherited from body

        let box_el = find_class(&doc, "box");
        let b = t.computed(box_el);
        assert_eq!(b.background_color, red());
        assert_eq!(b.border_top_width, 1.0);
        assert_eq!(b.border_style, [BorderStyle::Solid; 4]);
        assert_eq!(b.border_color, [blue(); 4]);

        let a = t.computed(find(&doc, "a"));
        assert_eq!(a.display, Display::Inline);
        assert_eq!(a.color, blue());

        let ul = t.computed(find(&doc, "ul"));
        assert_eq!(ul.padding_left, Length::Px(40.0));
    }

    // --- E2-M1: text-decoration / list-style ---

    #[test]
    fn text_decoration_underline() {
        let (doc, t) = style("<p>x</p>", "p { text-decoration: underline }");
        let d = t.computed(find(&doc, "p")).text_decoration_line;
        assert!(d.contains(TextDecorationLine::UNDERLINE));
        assert!(!d.contains(TextDecorationLine::OVERLINE));
        assert!(!d.contains(TextDecorationLine::LINE_THROUGH));
    }

    #[test]
    fn text_decoration_line_combines() {
        let (doc, t) = style("<p>x</p>", "p { text-decoration-line: underline overline }");
        let d = t.computed(find(&doc, "p")).text_decoration_line;
        assert!(d.contains(TextDecorationLine::UNDERLINE));
        assert!(d.contains(TextDecorationLine::OVERLINE));
        assert!(!d.contains(TextDecorationLine::LINE_THROUGH));
    }

    #[test]
    fn text_decoration_none() {
        let (doc, t) = style("<p>x</p>", "p { text-decoration: none }");
        assert!(t.computed(find(&doc, "p")).text_decoration_line.is_none());
    }

    #[test]
    fn text_decoration_shorthand_ignores_color_style() {
        // `underline` line keyword honored. (E41-M1 now also honors color/style;
        // see the dedicated tests below.)
        let (doc, t) = style("<p>x</p>", "p { text-decoration: underline solid red }");
        let d = t.computed(find(&doc, "p")).text_decoration_line;
        assert!(d.contains(TextDecorationLine::UNDERLINE));
    }

    // --- E41-M1: text-decoration-color / -style ---

    #[test]
    fn text_decoration_shorthand_line_color_style() {
        let (doc, t) = style("<p>x</p>", "p { text-decoration: underline wavy red }");
        let s = t.computed(find(&doc, "p"));
        assert!(s.text_decoration_line.contains(TextDecorationLine::UNDERLINE));
        assert_eq!(s.text_decoration_style, TextDecorationStyle::Wavy);
        assert_eq!(s.text_decoration_color, Some(red()));
    }

    #[test]
    fn text_decoration_color_longhand() {
        let (doc, t) = style("<p>x</p>", "p { text-decoration-color: blue }");
        assert_eq!(
            t.computed(find(&doc, "p")).text_decoration_color,
            Some(blue())
        );
    }

    #[test]
    fn text_decoration_style_longhand() {
        let (doc, t) = style("<p>x</p>", "p { text-decoration-style: dotted }");
        assert_eq!(
            t.computed(find(&doc, "p")).text_decoration_style,
            TextDecorationStyle::Dotted
        );
    }

    #[test]
    fn text_decoration_defaults() {
        let (doc, t) = style("<p>x</p>", "p { text-decoration: underline }");
        let s = t.computed(find(&doc, "p"));
        assert_eq!(s.text_decoration_color, None); // default = element color
        assert_eq!(s.text_decoration_style, TextDecorationStyle::Solid);
    }

    // --- E41-M2: text-decoration-thickness / text-underline-offset ---

    #[test]
    fn text_decoration_thickness_length() {
        let (doc, t) = style("<p>x</p>", "p { text-decoration-thickness: 4px }");
        assert_eq!(
            t.computed(find(&doc, "p")).text_decoration_thickness,
            Some(4.0)
        );
    }

    #[test]
    fn text_decoration_lengths_calc_and_percent() {
        // E134-M3: a `calc()` with a percentage; thickness goes down to a pixel.
        let (doc, t) = style(
            "<p>x</p>",
            "p { font-size: 20px; text-decoration: underline; \
             text-decoration-thickness: calc(10% + 0.9px); \
             text-underline-offset: calc(50% + 1em) }",
        );
        let s = t.computed(find(&doc, "p"));
        assert_eq!((s.own_decoration().thickness, s.text_underline_offset), (2.0, Some(30.0)));
    }

    #[test]
    fn auto_decoration_thickness_in_a_block() {
        // E134-M3: that of the block's text, but not in an inline box.
        let (doc, t) = style(
            "<div><p>x</p><b>x</b></div>",
            "div { font-size: 80px; text-decoration: underline } p, b { font-size: 20px }",
        );
        let of = |tag| t.computed(find(&doc, tag)).decoration_boxes().as_slice()[0].thickness;
        assert_eq!((of("p"), of("b")), (2.0, 8.0));
    }

    #[test]
    fn auto_positions_follow_the_language() {
        // E134-M4: also for elements that share every declaration.
        let (doc, t) = style(
            "<i lang=zh-CN><p>x</p></i><i lang=JA><b>x</b></i>",
            "p, b { writing-mode: vertical-rl; text-decoration: underline; \
             text-emphasis: dot; text-emphasis-position: auto }",
        );
        let of = |tag| {
            let s = t.computed(find(&doc, tag));
            (s.text_emphasis_over, s.text_underline_position)
        };
        assert_eq!(of("p"), (false, UnderlinePosition::Auto));
        assert_eq!(of("b"), (true, UnderlinePosition::Right));
    }

    #[test]
    fn text_decoration_thickness_auto() {
        let (doc, t) = style("<p>x</p>", "p { text-decoration-thickness: auto }");
        assert_eq!(t.computed(find(&doc, "p")).text_decoration_thickness, None);
    }

    #[test]
    fn text_underline_offset_length() {
        let (doc, t) = style("<p>x</p>", "p { text-underline-offset: 6px }");
        assert_eq!(t.computed(find(&doc, "p")).text_underline_offset, Some(6.0));
    }

    #[test]
    fn text_underline_offset_auto() {
        let (doc, t) = style("<p>x</p>", "p { text-underline-offset: auto }");
        assert_eq!(t.computed(find(&doc, "p")).text_underline_offset, None);
    }

    #[test]
    fn text_decoration_thickness_offset_defaults() {
        let (doc, t) = style("<p>x</p>", "p { text-decoration: underline }");
        let s = t.computed(find(&doc, "p"));
        assert_eq!(s.text_decoration_thickness, None); // auto = derived default
        assert_eq!(s.text_underline_offset, None); // auto = current behavior
    }

    // --- E41-M3: text-emphasis ---

    #[test]
    fn text_emphasis_shorthand_style_color() {
        let (doc, t) = style("<p>x</p>", "p { text-emphasis: filled dot red }");
        let s = t.computed(find(&doc, "p"));
        assert_eq!(
            s.text_emphasis.clone().map(|b| *b),
            Some(EmphasisMark {
                filled: true,
                shape: EmphasisShape::Dot
            })
        );
        assert_eq!(s.text_emphasis_color, Some(red()));
    }

    #[test]
    fn text_emphasis_style_open_circle() {
        let (doc, t) = style("<p>x</p>", "p { text-emphasis-style: open circle }");
        let s = t.computed(find(&doc, "p")).text_emphasis.clone().unwrap();
        assert!(!s.filled);
        assert_eq!(s.shape, EmphasisShape::Circle);
    }

    #[test]
    fn text_emphasis_style_string() {
        let (doc, t) = style("<p>x</p>", "p { text-emphasis-style: \"*\" }");
        assert_eq!(
            t.computed(find(&doc, "p")).text_emphasis.clone().map(|b| *b),
            Some(EmphasisMark {
                filled: true,
                shape: EmphasisShape::Str("*".into())
            })
        );
    }

    #[test]
    fn text_emphasis_style_none() {
        let (doc, t) = style("<p>x</p>", "p { text-emphasis-style: none }");
        assert_eq!(t.computed(find(&doc, "p")).text_emphasis, None);
    }

    #[test]
    fn text_emphasis_position_under() {
        let (doc, t) = style("<p>x</p>", "p { text-emphasis-position: under }");
        assert!(!t.computed(find(&doc, "p")).text_emphasis_over);
    }

    #[test]
    fn text_emphasis_position_default_over() {
        let (doc, t) = style("<p>x</p>", "p { text-emphasis: dot }");
        assert!(t.computed(find(&doc, "p")).text_emphasis_over);
    }

    #[test]
    fn text_emphasis_inherited() {
        let (doc, t) = style(
            "<p><span>x</span></p>",
            "p { text-emphasis: filled dot; text-emphasis-color: red }",
        );
        let s = t.computed(find(&doc, "span"));
        assert_eq!(
            s.text_emphasis.clone().map(|b| *b),
            Some(EmphasisMark {
                filled: true,
                shape: EmphasisShape::Dot
            })
        );
        assert_eq!(s.text_emphasis_color, Some(red()));
    }

    #[test]
    fn text_emphasis_default_absent() {
        let (doc, t) = style("<p>x</p>", "p { color: black }");
        let s = t.computed(find(&doc, "p"));
        assert_eq!(s.text_emphasis, None);
        assert_eq!(s.text_emphasis_color, None);
        assert!(s.text_emphasis_over);
    }

    // --- E51-M1: accent-color ---
    #[test]
    fn accent_color_value() {
        let (doc, t) = style("<input>", "input { accent-color: red }");
        assert_eq!(t.computed(find(&doc, "input")).accent_color, Some(red()));
    }

    #[test]
    fn accent_color_auto_is_none() {
        let (doc, t) = style("<input>", "input { accent-color: auto }");
        assert_eq!(t.computed(find(&doc, "input")).accent_color, None);
    }

    #[test]
    fn accent_color_default_none() {
        let (doc, t) = style("<input>", "input { color: black }");
        assert_eq!(t.computed(find(&doc, "input")).accent_color, None);
    }

    #[test]
    fn accent_color_inherited() {
        let (doc, t) = style("<div><input></div>", "div { accent-color: red }");
        // The child input inherits accent-color from its parent div.
        assert_eq!(t.computed(find(&doc, "input")).accent_color, Some(red()));
    }

    // --- E51-M2: appearance ---
    #[test]
    fn appearance_none_is_true() {
        let (doc, t) = style("<input>", "input { appearance: none }");
        assert!(t.computed(find(&doc, "input")).appearance_none);
    }

    #[test]
    fn appearance_auto_is_false() {
        let (doc, t) = style("<input>", "input { appearance: auto }");
        assert!(!t.computed(find(&doc, "input")).appearance_none);
    }

    #[test]
    fn appearance_default_false() {
        let (doc, t) = style("<input>", "input { color: black }");
        assert!(!t.computed(find(&doc, "input")).appearance_none);
    }

    #[test]
    fn webkit_appearance_none_is_true() {
        let (doc, t) = style("<input>", "input { -webkit-appearance: none }");
        assert!(t.computed(find(&doc, "input")).appearance_none);
    }

    #[test]
    fn appearance_not_inherited() {
        let (doc, t) = style("<div><input></div>", "div { appearance: none }");
        // appearance is NOT inherited — the child input keeps the default (auto).
        assert!(!t.computed(find(&doc, "input")).appearance_none);
    }

    // --- E51-M3: caret-color ---
    #[test]
    fn caret_color_value() {
        let (doc, t) = style("<input>", "input { caret-color: red }");
        assert_eq!(t.computed(find(&doc, "input")).caret_color, Some(red()));
    }

    #[test]
    fn caret_color_auto_is_none() {
        let (doc, t) = style("<input>", "input { caret-color: auto }");
        assert_eq!(t.computed(find(&doc, "input")).caret_color, None);
    }

    #[test]
    fn caret_color_default_none() {
        let (doc, t) = style("<input>", "input { color: black }");
        assert_eq!(t.computed(find(&doc, "input")).caret_color, None);
    }

    #[test]
    fn caret_color_inherited() {
        let (doc, t) = style("<div><input></div>", "div { caret-color: red }");
        assert_eq!(t.computed(find(&doc, "input")).caret_color, Some(red()));
    }

    // --- E51-M3: pointer-events ---
    #[test]
    fn pointer_events_none() {
        let (doc, t) = style("<div>x</div>", "div { pointer-events: none }");
        assert_eq!(
            t.computed(find(&doc, "div")).pointer_events,
            PointerEvents::None
        );
    }

    #[test]
    fn pointer_events_auto() {
        let (doc, t) = style("<div>x</div>", "div { pointer-events: auto }");
        assert_eq!(
            t.computed(find(&doc, "div")).pointer_events,
            PointerEvents::Auto
        );
    }

    #[test]
    fn pointer_events_default_auto() {
        let (doc, t) = style("<div>x</div>", "div { color: black }");
        assert_eq!(
            t.computed(find(&doc, "div")).pointer_events,
            PointerEvents::Auto
        );
    }

    #[test]
    fn pointer_events_inherited() {
        let (doc, t) = style("<div><span>x</span></div>", "div { pointer-events: none }");
        assert_eq!(
            t.computed(find(&doc, "span")).pointer_events,
            PointerEvents::None
        );
    }

    // --- E83-M3: visibility ---
    #[test]
    fn visibility_keywords() {
        let vis = |decl: &str| {
            let (doc, t) = style("<div>x</div>", &format!("div {{ {decl} }}"));
            t.computed(find(&doc, "div")).visibility
        };
        assert_eq!(vis("color: black"), Visibility::Visible);
        assert_eq!(vis("visibility: hidden"), Visibility::Hidden);
        assert_eq!(vis("visibility: collapse"), Visibility::Collapse);
        assert_eq!(vis("visibility: HIDDEN"), Visibility::Hidden);
        assert_eq!(vis("visibility: hidden; visibility: visible"), Visibility::Visible);
        // Invalid values are ignored: the earlier declaration stands.
        assert_eq!(vis("visibility: hidden; visibility: none"), Visibility::Hidden);
        assert_eq!(vis("visibility: hidden; visibility: 1"), Visibility::Hidden);
        assert_eq!(vis("visibility: hidden visible"), Visibility::Visible);
    }

    #[test]
    fn visibility_inherits_and_overrides() {
        let html = "<div><p><span>x</span><b>y</b><i>z</i></p></div>";
        let css = "div { visibility: hidden } span { visibility: visible } \
                   b { visibility: inherit } i { visibility: initial }";
        let (doc, t) = style(html, css);
        let vis = |tag| t.computed(find(&doc, tag)).visibility;
        assert_eq!(vis("p"), Visibility::Hidden);
        assert_eq!(vis("span"), Visibility::Visible);
        assert_eq!(vis("b"), Visibility::Hidden);
        assert_eq!(vis("i"), Visibility::Visible);
    }

    #[test]
    fn visibility_important_beats_higher_specificity() {
        let (doc, t) = style(
            "<p id='m' class='c'>x</p>",
            "#m { visibility: visible } .c { visibility: hidden !important }",
        );
        assert_eq!(t.computed(find(&doc, "p")).visibility, Visibility::Hidden);
    }

    // --- E51-M3: all ---
    #[test]
    fn all_initial_resets_properties() {
        let (doc, t) = style(
            "<p>x</p>",
            "p { color: red; font-size: 30px } p { all: initial }",
        );
        let c = t.computed(find(&doc, "p"));
        // color back to initial (black), font-size back to initial (16px).
        assert_eq!(c.color, black());
        assert_eq!(c.font_size, 16.0);
    }

    #[test]
    fn all_initial_preserves_custom_props() {
        let (doc, t) = style(
            "<p>x</p>",
            "p { --x: 5px; color: red } p { all: initial; color: var(--x) }",
        );
        let c = t.computed(find(&doc, "p"));
        // The custom property survives `all: initial`; resolving var(--x) to a
        // color fails (5px isn't a color) so color stays at the reset initial.
        assert_eq!(c.color, black());
    }

    #[test]
    fn all_initial_then_later_decl_applies() {
        // A declaration AFTER `all: initial` in the same rule still applies.
        let (doc, t) = style("<p>x</p>", "p { all: initial; color: blue }");
        assert_eq!(t.computed(find(&doc, "p")).color, blue());
    }

    // --- E84-M3: CSS-wide keywords ---
    #[test]
    fn inherit_takes_the_parent_value() {
        let css = "div { color: red; border: 2px solid red; margin-left: 7px; \
                   background-color: blue } \
                   p { color: blue; border: inherit; margin-left: inherit; \
                   background-color: inherit } #c { color: inherit }";
        let (doc, t) = style("<div><p id='c'>x</p></div>", css);
        let (d, p) = (t.computed(find(&doc, "div")), t.computed(find(&doc, "p")));
        assert_eq!(p.color, red());
        assert_eq!(p.border_top_width, 2.0);
        assert_eq!(p.border_left_width, 2.0);
        assert_eq!(p.border_style, d.border_style);
        assert_eq!(p.border_color, [red(); 4]);
        assert_eq!(p.margin_left, Length::Px(7.0));
        assert_eq!(p.background_color, blue());
        // Uppercase works; on the root element `inherit` is the initial value.
        let (doc, t) = style(
            "<div><p>x</p></div>",
            "html { color: red; color: inherit } div { color: blue } p { color: INHERIT }",
        );
        assert_eq!(t.computed(find(&doc, "html")).color, black());
        assert_eq!(t.computed(find(&doc, "p")).color, blue());
    }

    #[test]
    fn initial_resets_to_the_initial_value() {
        let css = "div { color: red; display: initial } p { color: initial }";
        let (doc, t) = style("<div><p>x</p></div>", css);
        assert_eq!(t.computed(find(&doc, "p")).color, black());
        assert_eq!(t.computed(find(&doc, "div")).display, Display::Inline);
        // An initial border color is currentColor again.
        let css = "p { color: red; border-color: blue; border-color: initial }";
        let (doc, t) = style("<p>x</p>", css);
        assert_eq!(t.computed(find(&doc, "p")).border_color, [red(); 4]);
    }

    // E116-M3: system colours apply (the parser keeps them keywords).
    #[test]
    fn system_colours_apply() {
        let (doc, t) = style("<p>x</p>", "p { color: Canvas; background-color: buttonface }");
        let p = t.computed(find(&doc, "p"));
        assert_eq!((p.color.r, p.background_color.r), (255, 239));
    }

    // E116-M3: `outline-style: auto` is kept (drawn solid), `hidden` is not
    // an outline style, and a negative math width clamps.
    #[test]
    fn outline_auto_is_kept_and_hidden_ignored() {
        let css = "p { outline: 2px auto red } p { outline-style: hidden }";
        let (doc, t) = style("<p>x</p>", css);
        let p = t.computed(find(&doc, "p"));
        assert_eq!(
            (p.outline.style, p.outline.width),
            (BorderStyle::Solid, 2.0)
        );
        assert_eq!(
            serialize::value(p, None, "outline-style").as_deref(),
            Some("auto")
        );
        let (doc, t) = style("<p>x</p>", "p { outline: solid calc(1px - 2em) }");
        assert_eq!(t.computed(find(&doc, "p")).outline.width, 0.0);
    }

    // E116-M1: an author `revert` takes the UA sheet's value.
    #[test]
    fn revert_takes_the_ua_value() {
        let css = "h1 { font-size: 10px; margin-top: 3px; border-top: 2px solid; \
                   font-size: revert; margin-top: revert; border-top-width: revert }";
        let (doc, t) = style("<h1>x</h1>", css);
        let h1 = t.computed(find(&doc, "h1"));
        assert_eq!(h1.font_size, 32.0);
        assert_eq!(h1.margin_top, Length::Px(0.67 * 32.0));
        assert_eq!(h1.border_top_width, 3.0, "the initial width, medium");
    }

    // E116-M1: an author background or border (not `revert`) disables the
    // native look; `appearance: menulist-button` keeps it.
    #[test]
    fn author_backgrounds_and_borders_disable_appearance() {
        for (css, fallback) in [
            ("", false),
            ("meter { background-color: red }", true),
            ("meter { border-top-left-radius: 0 }", true),
            ("meter { border: revert }", false),
            ("meter { background-repeat: repeat; border-collapse: collapse }", false),
            ("meter { color: red; width: 9px }", false),
            ("meter { background: red; appearance: auto }", true),
            ("meter { background: red; appearance: none; appearance: menulist-button }", false),
        ] {
            let (doc, t) = style("<meter></meter>", css);
            assert_eq!(t.computed(find(&doc, "meter")).appearance_fallback, fallback, "{css}");
        }
    }

    #[test]
    fn unset_and_revert_follow_inheritance() {
        for kw in ["unset", "revert", "revert-layer", "revert-rule"] {
            let css = format!(
                "div {{ color: red; padding: 5px }} \
                 p {{ color: blue; padding: 9px; color: {kw}; padding: {kw} }}"
            );
            let (doc, t) = style("<div><p>x</p></div>", &css);
            let p = t.computed(find(&doc, "p"));
            assert_eq!(p.color, red(), "{kw}"); // inherited → inherit
            assert_eq!(p.padding_left, Length::Px(0.0), "{kw}"); // not → initial
        }
    }

    #[test]
    fn css_wide_keywords_take_part_in_the_cascade() {
        // A later normal `inherit` loses to an earlier `!important` color.
        let css = "div { color: red } p { color: blue !important } p { color: inherit }";
        let (doc, t) = style("<div><p>x</p></div>", css);
        assert_eq!(t.computed(find(&doc, "p")).color, blue());
        // An inline-style `inherit` beats a rule.
        let (doc, t) = style(
            "<div><p style='color: inherit'>x</p></div>",
            "div { color: red } p { color: blue }",
        );
        assert_eq!(t.computed(find(&doc, "p")).color, red());
        // A longhand after a keyword shorthand still applies.
        let css = "div { margin: 4px } p { margin: inherit; margin-top: 1px }";
        let (doc, t) = style("<div><p>x</p></div>", css);
        let p = t.computed(find(&doc, "p"));
        assert_eq!(p.margin_top, Length::Px(1.0));
        assert_eq!(p.margin_left, Length::Px(4.0));
    }

    #[test]
    fn visibility_inherit_overrides_a_lower_priority_rule() {
        let css = "div { visibility: hidden } p { visibility: visible } #c { visibility: inherit }";
        let (doc, t) = style("<div><p id='c'>x</p></div>", css);
        assert_eq!(t.computed(find(&doc, "p")).visibility, Visibility::Hidden);
    }

    #[test]
    fn all_unset_resets_non_inherited_and_keeps_inheriting() {
        let css = "div { color: red; padding: 5px } \
                   p { color: blue; padding: 9px; display: flex; all: unset }";
        let (doc, t) = style("<div><p>x</p></div>", css);
        let p = t.computed(find(&doc, "p"));
        assert_eq!(p.color, red());
        assert_eq!(p.padding_left, Length::Px(0.0));
        assert_eq!(p.display, Display::Inline);
        // `all: inherit` takes non-inherited values from the parent too.
        let (doc, t) = style("<div><p>x</p></div>", "div { padding: 5px } p { all: inherit }");
        assert_eq!(t.computed(find(&doc, "p")).padding_left, Length::Px(5.0));
    }

    #[test]
    fn css_wide_keywords_on_logical_and_boxed_properties() {
        let css = "div { margin-left: 3px; translate: 4px 0 } \
                   p { margin-inline-start: inherit; translate: inherit } \
                   span { margin-left: 8px; margin-inline: initial }";
        let (doc, t) = style("<div><p>x</p><span>y</span></div>", css);
        let (d, p) = (t.computed(find(&doc, "div")), t.computed(find(&doc, "p")));
        assert_eq!(p.margin_left, Length::Px(3.0));
        assert!(p.individual_transform.is_some());
        assert_eq!(p.individual_transform, d.individual_transform);
        assert_eq!(t.computed(find(&doc, "span")).margin_left, Length::Px(0.0));
    }

    #[test]
    fn css_wide_keywords_on_custom_properties() {
        let css = "div { --x: red; color: blue } \
                   p { --x: green; --x: inherit; color: var(--x) } \
                   span { --x: initial; color: var(--x) }";
        let (doc, t) = style("<div><p>x</p><span>y</span></div>", css);
        assert_eq!(t.computed(find(&doc, "p")).color, red());
        // `--x` is undefined on the span → `var(--x)` is invalid → inherited.
        assert_eq!(t.computed(find(&doc, "span")).color, blue());
    }

    #[test]
    fn supports_css_wide_keywords() {
        let css = "@supports (display: inherit) { p { color: blue } } \
                   @supports (nonsense: inherit) { p { color: red } }";
        let (d, t) = style("<p>x</p>", css);
        assert_eq!(t.computed(find(&d, "p")).color, blue());
    }

    // --- E85-M2: `font` shorthand ---

    /// Computed style of the `<p>` in `<div><p>` under `css`.
    fn font_p(css: &str) -> ComputedStyle {
        let (doc, t) = style("<div><p>x</p></div>", css);
        t.computed(find(&doc, "p")).clone()
    }

    /// E149-M5: `light-dark()` follows `color-scheme`; `currentColor` in `color` is the
    /// parent's.
    #[test]
    fn colours_of_the_scheme() {
        let color = |css: &str| starfish_css::serialize_rgba(font_p(css).color);
        let (red, blue, lime) = ("rgb(255, 0, 0)", "rgb(0, 0, 255)", "rgb(0, 255, 0)");
        let with = |css: &str| color(&format!("p {{ color: light-dark(red, blue) }} {css}"));
        assert_eq!(with(""), red);
        assert_eq!(with("div { color-scheme: dark }"), blue);
        assert_eq!(with("p { color-scheme: only dark }"), blue);
        assert_eq!(with("p { color-scheme: light dark }"), red);
        assert_eq!(with("div { color-scheme: dark } p { color-scheme: normal }"), red);
        let dark = "div { color-scheme: dark; color: lime }";
        let night = |p: &str| font_p(&format!("{dark} p {{ {p} }}"));
        let color_of = |p: &str| starfish_css::serialize_rgba(night(p).color);
        assert_eq!(color_of("color: light-dark(red, light-dark(red, currentColor))"), lime);
        assert_eq!(color_of("color: color-mix(in srgb, light-dark(red, blue), blue)"), blue);
        let g = night("background: linear-gradient(light-dark(red, blue), red)");
        let BgImage::Gradient(g) = &g.background_layers[0].image else { panic!() };
        assert_eq!(g.stops[0].color.b, 255);
        let half = "p { color: color-mix(in srgb, currentColor, black) }";
        assert_eq!(color(&format!("div {{ color: rgb(200, 0, 0) }} {half}")), "rgb(100, 0, 0)");
        // A var() in the arguments leaves the others as they are.
        let g = font_p(
            "p { --a: 5px; background: linear-gradient(oklch(0.8 0.4 150) var(--a), red) }",
        );
        let BgImage::Gradient(g) = &g.background_layers[0].image else { panic!() };
        assert!(g.stops[0].wide.is_some() && g.stops[0].pos == Some(GradientStopPos::Px(5.0)));
        let set = "background-image: image-set(url(b.png) -1x)";
        let bg = font_p(&format!("p {{ background-image: url(a.png); {set} }}"));
        assert!(matches!(&bg.background_layers[0].image, BgImage::Url(u) if u == "a.png"));
    }

    /// E149-M5: what a dark scheme changes: the initial `color`, that of links, the system
    /// colours, and what `normal` is after a `<meta>`.
    #[test]
    fn a_dark_scheme() {
        let rgb = starfish_css::serialize_rgba;
        let page = |head: &str, css: &str| {
            let html = format!("<html><head>{head}</head><body><a href=x>a</a></body></html>");
            let (doc, t) = style(&html, css);
            let of = |tag| t.computed(find(&doc, tag)).clone();
            (of("html"), of("body"), of("a"))
        };
        let (html, body, a) = page("", ":root { color-scheme: dark }");
        assert!(html.dark && body.dark);
        assert_eq!(rgb(body.color), "rgb(255, 255, 255)");
        assert_eq!(rgb(a.color), "rgb(158, 158, 255)");
        let (_, body, a) = page("", ":root { color-scheme: only light }");
        let link = "rgb(0, 0, 238)".to_string();
        assert_eq!((rgb(body.color), rgb(a.color)), ("rgb(0, 0, 0)".into(), link));
        let (_, _, a) = page("", "a { color: CanvasText; border-color: currentColor; \
            color-scheme: dark } * { color-scheme: light }");
        assert_eq!(rgb(a.color), "rgb(255, 255, 255)");
        let (_, _, a) = page("", "a { all: initial; color-scheme: dark }");
        assert!(a.dark && rgb(a.color) == "rgb(255, 255, 255)");
        // The colour of a page is its own, before or after the scheme.
        let (html, ..) = page("", ":root { color: red; color-scheme: dark }");
        assert_eq!(rgb(html.color), "rgb(255, 0, 0)");
        let dark = "<meta name=Color-Scheme content='x y,'><meta name=color-scheme content=dark>";
        let (_, body, _) = page(dark, "body { background: Canvas; border-color: Field }");
        assert_eq!(rgb(body.color), "rgb(255, 255, 255)");
        assert_eq!(rgb(body.background_color), "rgb(18, 18, 18)");
        let (_, body, _) = page(dark, "body { color-scheme: light; color: initial }");
        assert_eq!(rgb(body.color), "rgb(0, 0, 0)");
        let (_, body, a) = page(dark, "body { color-scheme: light } a { color-scheme: normal }");
        assert!(!body.dark && a.dark);
        let (_, body, _) = page("<meta name=color-scheme content='light dark'>", "");
        assert!(!body.dark);
        // A word that is no colour stays, and so does one in a string.
        let (_, body, _) = page(dark, "body { grid-row: field; background: \
            linear-gradient(color-mix(in srgb, canvas, canvas), LinkText) }");
        assert_eq!(serialize::value(&body, None, "grid-row-start").unwrap(), "field");
        let BgImage::Gradient(g) = &body.background_layers[0].image else { panic!() };
        assert_eq!((g.stops[0].color.r, g.stops[1].color.r), (18, 158));
    }

    /// E149-M2: they go to the font with the axes, and each is a property of its own.
    #[test]
    fn what_a_font_is_asked_for() {
        let css = "div { font-synthesis: none; font: condensed oblique 10deg 20px X; \
                   font-size-adjust: 0.5; font-variation-settings: 'wght' 300 } ";
        let of = |more: &str, name: &str| {
            serialize::value(&font_p(&format!("{css} p {{ {more} }}")), None, name).unwrap()
        };
        assert_eq!(of("", "font-stretch"), "75%");
        assert_eq!(of("", "font-style"), "oblique 10deg");
        assert_eq!(of("", "font-size-adjust"), "0.5");
        assert_eq!(of("", "font-synthesis-style"), "none");
        assert_eq!(of("", "font-synthesis-weight"), "none");
        assert_eq!(of("font-synthesis-weight: auto", "font-synthesis-weight"), "auto");
        assert_eq!(of("font: 10px Y", "font-synthesis-style"), "none");
        assert_eq!(of("font: 10px Y", "font-stretch"), "100%");
        assert_eq!(of("font-style: italic", "font-style"), "italic");
        assert_eq!(of("font-stretch: calc(50% + 10%)", "font-stretch"), "60%");
        assert_eq!(of("font-stretch: initial", "font-stretch"), "100%");
        let p = font_p(&format!("{css} p {{ font-variation-settings: initial }}"));
        assert!(p.font_variations().iter().all(|v| v.0[0] == 0));
        assert_eq!(p.font_extra(FONT_STRETCH), Some(75.0));
        assert_eq!(font_p("p { font-weight: 9000 }").font_weight, FontWeight(400));
    }

    /// E108-M7: the default size of `monospace` text is 13px, not 16.
    #[test]
    fn monospace_default_size() {
        let size = |css: &str| font_p(css).font_size;
        assert_eq!(size("p { font-family: monospace }"), 13.0);
        assert_eq!(size("p { font-family: monospace, monospace }"), 16.0);
        assert_eq!(size("div { font-family: monospace }"), 13.0);
        assert_eq!(size("div { font-family: monospace } p { font-family: serif }"), 16.0);
        assert_eq!(size("p { font-family: monospace; font-size: 2em; color: red }"), 26.0);
        assert_eq!(size("p { font-size: 20px; font-family: monospace }"), 20.0);
        assert_eq!(size("div { font-size: 20px } p { font-size: 1em; font-family: monospace }"), 20.0);
        assert_eq!(size("div { font: 20px serif } p { font-family: monospace }"), 20.0);
        // E108-M6: `rem` is the root's size, whatever the family.
        assert_eq!(size("div { font-family: monospace; font-size: 1.5em } p { font: 1rem serif }"), 16.0);
    }

    #[test]
    fn font_shorthand_sets_every_longhand() {
        let p = font_p("p { font: italic bold 12px/2 monospace }");
        assert_eq!(p.font_style, FontStyle::Italic);
        assert_eq!(p.font_weight, FontWeight(700));
        assert_eq!(p.font_size, 12.0);
        assert_eq!(p.line_height, LineHeight::Number(2.0));
        assert_eq!(p.font_family, ["monospace"]);

        let p = font_p("p { font: normal small-caps 600 condensed 14px Georgia }");
        assert_eq!(p.font_variant_caps, computed::FontVariantCaps::SmallCaps);
        assert_eq!(p.font_weight, FontWeight(600));
        assert_eq!((p.font_size, p.font_style), (14.0, FontStyle::Normal));
        assert_eq!(p.font_family, ["Georgia"]);

        let p = font_p("p { font: oblique 10deg 14px x }");
        assert_eq!((p.font_style, p.font_size), (FontStyle::Oblique, 14.0));

        let longhand = font_p("p { font-family: \"Helvetica Neue\", Arial, sans-serif }");
        let p = font_p("p { font: 12px \"Helvetica Neue\", Arial, sans-serif }");
        assert_eq!(p.font_family.len(), 3);
        assert_eq!(p.font_family, longhand.font_family);
    }

    #[test]
    fn font_shorthand_resets_omitted_longhands() {
        let p = font_p(
            "p { font-weight: bold; font-style: italic; line-height: 3; \
             font-variant: small-caps; font-kerning: none; font: 20px serif }",
        );
        let init = ComputedStyle::initial();
        assert_eq!(p.font_weight, init.font_weight);
        assert_eq!(p.font_style, init.font_style);
        assert_eq!(p.line_height, LineHeight::Normal);
        assert_eq!(p.font_variant_caps, init.font_variant_caps);
        assert_eq!(p.font_kerning, init.font_kerning);
        // The parent's values are reset too, not inherited.
        let p = font_p("div { font-weight: bold; line-height: 3 } p { font: 20px serif }");
        assert_eq!((p.font_weight, p.line_height), (FontWeight(400), LineHeight::Normal));
    }

    #[test]
    fn font_shorthand_size_follows_cascade_order() {
        assert_eq!(font_p("p { font: 20px serif; font-size: 10px }").font_size, 10.0);
        assert_eq!(font_p("p { font-size: 10px; font: 20px serif }").font_size, 20.0);
        let p = font_p("p { font-size: 10px !important; font: 20px serif }");
        assert_eq!(p.font_size, 10.0);
        assert_eq!(p.font_family, ["serif"]);
        // A later longhand survives the shorthand's second application.
        let p = font_p("p { font: bold 20px serif; font-weight: 300; font-size: 10px }");
        assert_eq!((p.font_weight, p.font_size), (FontWeight(300), 10.0));
    }

    #[test]
    fn font_shorthand_size_units_and_em_basis() {
        assert_eq!(font_p("p { font: 20px serif; width: 2em }").width, Length::Px(40.0));
        assert_eq!(font_p("div { font-size: 10px } p { font: 2em serif }").font_size, 20.0);
        assert_eq!(font_p("div { font-size: 10px } p { font: 150% serif }").font_size, 15.0);
        assert_eq!(font_p("div { font-size: 10px } p { font: larger serif }").font_size, 12.0);
        assert_eq!(font_p("p { font: x-large serif }").font_size, 24.0);
        assert_eq!(font_p("p { font: calc(10px + 5px) serif }").font_size, 15.0);
        // An `em` line-height resolves against the shorthand's size.
        assert_eq!(font_p("p { font: 20px/1.5em serif }").line_height, LineHeight::Px(30.0));
        // E141-M2: of the element's own size.
        let s = font_p("p { font: 20px/1.5em serif; font-size: 40px }");
        assert_eq!(s.line_height, LineHeight::Px(60.0));
        assert_eq!(font_p("p { --f: bold 20px serif; font: var(--f) }").font_size, 20.0);
    }

    #[test]
    fn font_shorthand_invalid_is_ignored() {
        for bad in ["bold", "12px", "serif 12px", "12px/x serif", "12px serif 4px"] {
            let p = font_p(&format!(
                "p {{ font-size: 30px; font-weight: bold; font-family: Arial; font: {bad} }}"
            ));
            assert_eq!(p.font_size, 30.0, "{bad}");
            assert_eq!(p.font_weight, FontWeight(700), "{bad}");
            assert_eq!(p.font_family, ["Arial"], "{bad}");
        }
    }

    #[test]
    fn font_shorthand_system_and_css_wide_keywords() {
        let init = ComputedStyle::initial();
        let css = "div { font: italic 20px serif } p { font-weight: bold; font: caption }";
        let p = font_p(css);
        assert_eq!((p.font_size, p.font_weight), (init.font_size, init.font_weight));
        assert_eq!((p.font_style, &p.font_family), (init.font_style, &init.font_family));

        let p = font_p("div { font: italic 20px serif } p { font: initial }");
        assert_eq!((p.font_size, p.font_style), (init.font_size, init.font_style));
        assert_eq!(p.font_family, init.font_family);

        // `font: inherit` undoes a control's own font rules.
        let (doc, t) = style(
            "<div><input></div>",
            "div { font: italic 20px/2 serif } \
             input { font-size: 13px; font-family: Arial; font-style: normal; font: inherit }",
        );
        let i = t.computed(find(&doc, "input"));
        assert_eq!((i.font_size, i.font_style), (20.0, FontStyle::Italic));
        assert_eq!(i.line_height, LineHeight::Number(2.0));
        assert_eq!(i.font_family, ["serif"]);
    }

    #[test]
    fn font_shorthand_supports_and_pseudo() {
        let css = "@supports (font: 12px serif) { p { color: blue } } \
                   @supports (font: bold) { p { color: red } }";
        assert_eq!(font_p(css).color, blue());

        let css = "div { font-size: 10px } \
                   div::before { content: 'x'; font: bold 2em serif; width: 2em; font-size: 3em }";
        let (doc, t) = style("<div>x</div>", css);
        let (b, _) = t.pseudo(find(&doc, "div"), PseudoElement::Before).unwrap();
        assert_eq!((b.font_weight, b.font_size), (FontWeight(700), 30.0));
        assert_eq!(b.width, Length::Px(60.0));
        assert_eq!(b.font_family, ["serif"]);
    }

    #[test]
    fn list_style_type_values() {
        let (doc, t) = style("<ul><li>a</li></ul>", "li { list-style-type: square }");
        assert_eq!(
            t.computed(find(&doc, "li")).list_style_type,
            ListStyleType::Square
        );
        let (doc2, t2) = style("<ul><li>a</li></ul>", "li { list-style-type: none }");
        assert_eq!(
            t2.computed(find(&doc2, "li")).list_style_type,
            ListStyleType::None
        );
    }

    // E42-M3: `list-style-type: <name>` resolves a registered @counter-style.
    #[test]
    fn custom_counter_style_resolved() {
        let (doc, t) = style(
            "<ul><li>a</li></ul>",
            "@counter-style box { system: cyclic; symbols: \"\u{25AA}\" } \
             ul { list-style-type: box }",
        );
        let cs = t
            .computed(find(&doc, "ul"))
            .list_style_custom
            .clone()
            .expect("custom counter style resolved");
        assert_eq!(cs.system, CounterSystem::Cyclic);
        assert_eq!(cs.format_marker(1), "\u{25AA}. ");
        // Inherits to the <li>.
        assert!(t.computed(find(&doc, "li")).list_style_custom.is_some());
    }

    #[test]
    fn custom_counter_style_numeric_counts() {
        let (doc, t) = style(
            "<ul><li>a</li></ul>",
            "@counter-style g { system: numeric; symbols: \"0\" \"1\" \"2\"; suffix: \"\" } \
             ul { list-style-type: g }",
        );
        let cs = t.computed(find(&doc, "ul")).list_style_custom.clone().unwrap();
        let got: Vec<String> = (1..=4).map(|v| cs.format_marker(v)).collect();
        assert_eq!(got, ["1", "2", "10", "11"]);
    }

    /// E108-M6: `symbols()`, a counter style with no name.
    #[test]
    fn symbols_function() {
        let (doc, t) = style("<ul><li>a</li></ul>", "ul { list-style-type: symbols(cyclic '*' '\\2020') }");
        let cs = t.computed(find(&doc, "ul")).list_style_custom.clone().unwrap();
        assert_eq!([1, 2, 3].map(|v| cs.format_marker(v)), ["* ", "\u{2020} ", "* "]);
        assert_eq!(crate::counters::format_in(3, Some(" symbols(numeric '0' '1')"), CounterStyleKind::Decimal), "11");
        assert!(crate::counters::symbols_fn("alphabetic 'a'").is_none());
    }

    /// E108-M6: `system: extends` another `@counter-style`.
    #[test]
    fn custom_counter_style_extends() {
        let (doc, t) = style(
            "<ul><li>a</li></ul>",
            "@counter-style a { system: fixed; symbols: Y E S; suffix: ')' } \
             @counter-style b { system: extends a; prefix: '<' } ul { list-style-type: b }",
        );
        let cs = t.computed(find(&doc, "ul")).list_style_custom.clone().unwrap();
        assert_eq!([1, 3, 4].map(|v| cs.format_marker(v)), ["<Y)", "<S)", "<4)"]);
    }

    // E53-M1: `list-style-image: url(...)` / `none`, inheritance, and the
    // `list-style` shorthand picking up the image url.
    #[test]
    fn currentcolor_is_the_color_that_wins() {
        // E215-M8: also in a rule before that of the colour, and `all` leaves it alone.
        let css = "p{color:red;background-color:currentcolor} body p{color:lime} \
                   div{color:lime} body div{all:initial;color:lime;background-color:currentcolor}";
        let (doc, t) = style("<body><p>a</p><div>b</div></body>", css);
        for tag in ["p", "div"] {
            let s = t.computed(find(&doc, tag));
            assert_eq!((s.color.g, s.background_color.g), (255, 255), "{tag}");
        }
    }

    #[test]
    fn list_style_image_url_and_none() {
        let (doc, t) = style("<ul><li>a</li></ul>", "ul { list-style-image: url(d.png) }");
        assert_eq!(
            t.computed(find(&doc, "ul")).list_style_image.as_deref(),
            Some("d.png")
        );
        // Inherits to the <li>.
        assert_eq!(
            t.computed(find(&doc, "li")).list_style_image.as_deref(),
            Some("d.png")
        );

        let (doc2, t2) = style(
            "<ul><li>a</li></ul>",
            "ul { list-style-image: url(d.png) } li { list-style-image: none }",
        );
        assert_eq!(t2.computed(find(&doc2, "li")).list_style_image, None);
    }

    // E68-M1: border-image longhands compose into one `Option<Box<BorderImage>>`.
    #[test]
    fn border_image_source_url() {
        let (doc, t) = style(
            "<div>x</div>",
            "div { border-image-source: url(x.png) }",
        );
        let bi = t
            .computed(find(&doc, "div"))
            .border_image
            .as_deref()
            .expect("border_image set");
        assert_eq!(bi.source, Some(crate::BgImage::Url("x.png".into())));
        // NOT inherited: a child element keeps None.
    }

    #[test]
    fn border_image_slice_all() {
        let (doc, t) = style(
            "<div>x</div>",
            "div { border-image-slice: 16 }",
        );
        let bi = t
            .computed(find(&doc, "div"))
            .border_image
            .as_deref()
            .expect("border_image set");
        assert_eq!(
            (bi.slice.top, bi.slice.right, bi.slice.bottom, bi.slice.left),
            (16.0, 16.0, 16.0, 16.0)
        );
        assert_eq!(bi.slice.percent, [false; 4]);
        assert!(!bi.slice.fill);
    }

    #[test]
    fn border_image_slice_two_values_percent() {
        // `10% 20%` → V H: top/bottom = 10%, left/right = 20%; all percent.
        let (doc, t) = style(
            "<div>x</div>",
            "div { border-image-slice: 10% 20% }",
        );
        let bi = t
            .computed(find(&doc, "div"))
            .border_image
            .as_deref()
            .expect("border_image set");
        assert_eq!(bi.slice.top, 0.1);
        assert_eq!(bi.slice.bottom, 0.1);
        assert_eq!(bi.slice.right, 0.2);
        assert_eq!(bi.slice.left, 0.2);
        assert_eq!(bi.slice.percent, [true; 4]);
    }

    #[test]
    fn border_image_slice_fill_keyword() {
        let (doc, t) = style("<div>x</div>", "div { border-image-slice: 5 fill }");
        let bi = t
            .computed(find(&doc, "div"))
            .border_image
            .as_deref()
            .expect("border_image set");
        assert!(bi.slice.fill);
        assert_eq!(bi.slice.top, 5.0);
    }

    // E68-M2: border-image-repeat + border-image-width.
    #[test]
    fn border_image_repeat_round_space() {
        use crate::BorderImageRepeat;
        let (doc, t) = style("<div>x</div>", "div { border-image-repeat: round space }");
        let bi = t
            .computed(find(&doc, "div"))
            .border_image
            .as_deref()
            .expect("border_image set");
        assert_eq!(
            bi.repeat,
            [BorderImageRepeat::Round, BorderImageRepeat::Space]
        );
    }

    #[test]
    fn border_image_width_two_values() {
        use crate::BorderImageWidth;
        // `8 auto` → V H edge shorthand: top/bottom = 8 (Number), left/right = auto.
        let (doc, t) = style("<div>x</div>", "div { border-image-width: 8 auto }");
        let bi = t
            .computed(find(&doc, "div"))
            .border_image
            .as_deref()
            .expect("border_image set");
        // [top, right, bottom, left]
        assert_eq!(
            bi.width,
            [
                BorderImageWidth::Number(8.0),
                BorderImageWidth::Auto,
                BorderImageWidth::Number(8.0),
                BorderImageWidth::Auto,
            ]
        );
    }

    // E68-M3: border-image-outset + the `border-image` shorthand + gradient source.
    #[test]
    fn border_image_outset_two_values() {
        let (doc, t) = style("<div>x</div>", "div { border-image-outset: 4 8 }");
        let bi = t
            .computed(find(&doc, "div"))
            .border_image
            .as_deref()
            .expect("border_image set");
        // `4 8` → V H: top/bottom = 4, left/right = 8 → [t, r, b, l].
        let n = crate::BorderImageWidth::Number;
        assert_eq!(bi.outset, [n(4.0), n(8.0), n(4.0), n(8.0)]);
    }

    #[test]
    fn border_image_shorthand_full() {
        use crate::{BgImage, BorderImageRepeat, BorderImageWidth};
        let (doc, t) = style(
            "<div>x</div>",
            "div { border-image: url(x.png) 16 / 8 / 4 round }",
        );
        let bi = t
            .computed(find(&doc, "div"))
            .border_image
            .as_deref()
            .expect("border_image set");
        assert_eq!(bi.source, Some(BgImage::Url("x.png".into())));
        assert_eq!(
            (bi.slice.top, bi.slice.right, bi.slice.bottom, bi.slice.left),
            (16.0, 16.0, 16.0, 16.0)
        );
        assert_eq!(bi.width, [BorderImageWidth::Number(8.0); 4]);
        assert_eq!(bi.outset, [BorderImageWidth::Number(4.0); 4]);
        assert_eq!(bi.repeat, [BorderImageRepeat::Round; 2]);
    }

    #[test]
    fn border_image_shorthand_source_slice_fill() {
        use crate::BgImage;
        let (doc, t) = style("<div>x</div>", "div { border-image: url(x.png) 30 fill }");
        let bi = t
            .computed(find(&doc, "div"))
            .border_image
            .as_deref()
            .expect("border_image set");
        assert_eq!(bi.source, Some(BgImage::Url("x.png".into())));
        assert_eq!(bi.slice.top, 30.0);
        assert!(bi.slice.fill);
    }

    #[test]
    fn border_image_gradient_source() {
        use crate::BgImage;
        let (doc, t) = style(
            "<div>x</div>",
            "div { border-image-source: linear-gradient(45deg, red, blue) }",
        );
        let bi = t
            .computed(find(&doc, "div"))
            .border_image
            .as_deref()
            .expect("border_image set");
        assert!(matches!(
            bi.source,
            Some(BgImage::Gradient(_))
        ));
    }

    #[test]
    fn list_style_shorthand_sets_image() {
        let (doc, t) = style(
            "<ul><li>a</li></ul>",
            "ul { list-style: square url(d.png) }",
        );
        let s = t.computed(find(&doc, "ul"));
        assert_eq!(s.list_style_image.as_deref(), Some("d.png"));
        assert_eq!(s.list_style_type, ListStyleType::Square);
    }

    #[test]
    fn unknown_list_style_type_without_rule_unchanged() {
        // A custom name with no matching @counter-style leaves the type untouched
        // (UA default) and sets no custom style.
        let (doc, t) = style("<ul><li>a</li></ul>", "ul { list-style-type: bogus }");
        let s = t.computed(find(&doc, "ul"));
        assert_eq!(s.list_style_type, ListStyleType::Disc);
        assert!(s.list_style_custom.is_none());
    }

    #[test]
    fn list_style_shorthand_type() {
        let (doc, t) = style("<ul><li>a</li></ul>", "ul { list-style: circle }");
        assert_eq!(
            t.computed(find(&doc, "ul")).list_style_type,
            ListStyleType::Circle
        );
    }

    #[test]
    fn ua_list_style_defaults() {
        let (doc, t) = style("<ul><li>a</li></ul><ol><li>b</li></ol>", "");
        assert_eq!(
            t.computed(find(&doc, "ul")).list_style_type,
            ListStyleType::Disc
        );
        assert_eq!(
            t.computed(find(&doc, "ol")).list_style_type,
            ListStyleType::Counter(CounterStyleKind::Decimal)
        );
    }

    #[test]
    fn list_style_inherits_to_li() {
        let (doc, t) = style("<ul><li>a</li></ul>", "ul { list-style-type: square }");
        // <li> has no own list-style-type → inherits the <ul>'s computed Square.
        assert_eq!(
            t.computed(find(&doc, "li")).list_style_type,
            ListStyleType::Square
        );
    }

    #[test]
    fn text_decoration_not_inherited() {
        let (doc, t) = style("<p>a<span>b</span></p>", "p { text-decoration: underline }");
        // span does not inherit the parent's text-decoration-line.
        assert!(t
            .computed(find(&doc, "span"))
            .text_decoration_line
            .is_none());
    }

    // --- E2-M2: position / float / clear / offsets ---

    #[test]
    fn position_values() {
        use Position::*;
        for (kw, want) in [
            ("static", Static),
            ("relative", Relative),
            ("absolute", Absolute),
            ("fixed", Fixed),
            ("sticky", Sticky),
        ] {
            let (doc, t) = style("<p>x</p>", &format!("p {{ position: {kw} }}"));
            assert_eq!(t.computed(find(&doc, "p")).position, want);
        }
    }

    #[test]
    fn position_bogus_stays_static() {
        let (doc, t) = style("<p>x</p>", "p { position: sticky-ish }");
        assert_eq!(t.computed(find(&doc, "p")).position, Position::Static);
    }

    #[test]
    fn float_values() {
        let (doc, t) = style("<p>x</p>", "p { float: left }");
        assert_eq!(t.computed(find(&doc, "p")).float, Float::Left);
        let (doc2, t2) = style("<p>x</p>", "p { float: right }");
        assert_eq!(t2.computed(find(&doc2, "p")).float, Float::Right);
        let (doc3, t3) = style("<p>x</p>", "p { float: none }");
        assert_eq!(t3.computed(find(&doc3, "p")).float, Float::None);
    }

    #[test]
    fn clear_both() {
        let (doc, t) = style("<p>x</p>", "p { clear: both }");
        assert_eq!(t.computed(find(&doc, "p")).clear, Clear::Both);
    }

    #[test]
    fn offset_lengths_incl_negative_and_percent() {
        let (doc, t) = style(
            "<p>x</p>",
            "p { top: 10px; left: -5px; right: 50%; bottom: auto }",
        );
        let p = t.computed(find(&doc, "p"));
        assert_eq!(p.top, Length::Px(10.0));
        assert_eq!(p.left, Length::Px(-5.0));
        assert_eq!(p.right, Length::Percent(50.0));
        assert_eq!(p.bottom, Length::Auto);
    }

    #[test]
    fn positioning_not_inherited() {
        let (doc, t) = style(
            "<div><p>x</p></div>",
            "div { position: relative; float: left; clear: both; top: 5px }",
        );
        let p = t.computed(find(&doc, "p"));
        assert_eq!(p.position, Position::Static);
        assert_eq!(p.float, Float::None);
        assert_eq!(p.clear, Clear::None);
        assert_eq!(p.top, Length::Auto);
    }

    // --- E16-M4: text-overflow ---

    #[test]
    fn text_overflow_values() {
        let (doc, t) = style("<p>x</p>", "p { text-overflow: ellipsis }");
        assert_eq!(
            t.computed(find(&doc, "p")).text_overflow,
            TextOverflow::Ellipsis
        );
        let (doc2, t2) = style("<p>x</p>", "p { text-overflow: clip }");
        assert_eq!(
            t2.computed(find(&doc2, "p")).text_overflow,
            TextOverflow::Clip
        );
    }

    // E37-M1: overflow: scroll | auto parse to their own values.
    #[test]
    fn overflow_scroll_auto_values() {
        let (doc, t) = style("<p>x</p>", "p { overflow: scroll }");
        assert_eq!(t.computed(find(&doc, "p")).overflow.y, Overflow::Scroll);
        let (doc2, t2) = style("<p>x</p>", "p { overflow: auto }");
        assert_eq!(t2.computed(find(&doc2, "p")).overflow.x, Overflow::Auto);
        // E108-M8: each axis has its own, and one that scrolls makes the other.
        use Overflow::*;
        for (css, x, y) in [
            ("overflow-x: hidden", Hidden, Auto),
            ("overflow: clip visible", Clip, Visible),
            ("overflow: scroll clip", Scroll, Clip),
            ("overflow: hidden; overflow-y: visible", Hidden, Auto),
            ("overflow-block: clip", Visible, Clip),
            ("writing-mode: vertical-rl; overflow-block: clip", Clip, Visible),
            ("overflow: clip; overflow: hidden foo; overflow-x: auto auto", Clip, Clip),
            ("overflow: clip; overflow-y: initial", Clip, Visible),
        ] {
            let (doc, t) = style("<p>x</p>", &format!("p {{ {css} }}"));
            assert_eq!(t.computed(find(&doc, "p")).overflow, Overflows { x, y }, "{css}");
        }
    }

    #[test]
    fn text_overflow_not_inherited() {
        let (doc, t) = style("<p>a<span>b</span></p>", "p { text-overflow: ellipsis }");
        // The child does not inherit text-overflow → stays at the initial Clip.
        assert_eq!(
            t.computed(find(&doc, "span")).text_overflow,
            TextOverflow::Clip
        );
    }

    #[test]
    fn text_overflow_initial_is_clip() {
        let (doc, t) = style("<p>x</p>", "");
        assert_eq!(
            t.computed(find(&doc, "p")).text_overflow,
            TextOverflow::Clip
        );
    }

    // --- E37-M3: scrollbar-width / scrollbar-color / scroll-snap ---

    #[test]
    fn scrollbar_width_values() {
        let (doc, t) = style("<p>x</p>", "p { scrollbar-width: none }");
        assert_eq!(
            t.computed(find(&doc, "p")).scrollbar_width,
            ScrollbarWidth::None
        );
        let (doc2, t2) = style("<p>x</p>", "p { scrollbar-width: thin }");
        assert_eq!(
            t2.computed(find(&doc2, "p")).scrollbar_width,
            ScrollbarWidth::Thin
        );
        let (doc3, t3) = style("<p>x</p>", "p { scrollbar-width: auto }");
        assert_eq!(
            t3.computed(find(&doc3, "p")).scrollbar_width,
            ScrollbarWidth::Auto
        );
    }

    #[test]
    fn scrollbar_width_initial_is_auto_not_inherited() {
        let (doc, t) = style("<p><span>x</span></p>", "p { scrollbar-width: none }");
        // initial Auto on a node without the property.
        assert_eq!(
            t.computed(find(&doc, "p")).scrollbar_width,
            ScrollbarWidth::None
        );
        // NOT inherited: the child stays at the initial Auto.
        assert_eq!(
            t.computed(find(&doc, "span")).scrollbar_width,
            ScrollbarWidth::Auto
        );
    }

    // --- E60-M1: scrollbar-gutter ---

    #[test]
    fn scrollbar_gutter_values() {
        let (doc, t) = style("<p>x</p>", "p { scrollbar-gutter: stable }");
        assert_eq!(
            t.computed(find(&doc, "p")).scrollbar_gutter,
            ScrollbarGutter::Stable
        );
        let (doc2, t2) = style("<p>x</p>", "p { scrollbar-gutter: stable both-edges }");
        assert_eq!(
            t2.computed(find(&doc2, "p")).scrollbar_gutter,
            ScrollbarGutter::StableBothEdges
        );
        // initial / `auto` → Auto, NOT inherited to the child.
        let (doc3, t3) = style("<p><span>x</span></p>", "p { scrollbar-gutter: auto }");
        assert_eq!(
            t3.computed(find(&doc3, "p")).scrollbar_gutter,
            ScrollbarGutter::Auto
        );
        assert_eq!(
            t3.computed(find(&doc3, "span")).scrollbar_gutter,
            ScrollbarGutter::Auto
        );
    }

    // --- E60-M2: scroll-padding / scroll-margin ---

    #[test]
    fn scroll_padding_shorthand_two_values() {
        use computed::LengthPct;
        let (doc, t) = style("<p>x</p>", "p { scroll-padding: 10px 20px }");
        // top/bottom = 10, right/left = 20 (TRBL).
        assert_eq!(
            t.computed(find(&doc, "p")).scroll_padding(),
            [
                LengthPct::Px(10.0),
                LengthPct::Px(20.0),
                LengthPct::Px(10.0),
                LengthPct::Px(20.0)
            ]
        );
    }

    #[test]
    fn scroll_margin_top_longhand() {
        let (doc, t) = style("<p>x</p>", "p { scroll-margin-top: 8px }");
        assert_eq!(t.computed(find(&doc, "p")).scroll_margin(), [8.0, 0.0, 0.0, 0.0]);
    }

    #[test]
    fn scroll_padding_auto_is_zero() {
        use computed::LengthPct;
        let (doc, t) = style("<p>x</p>", "p { scroll-padding: auto }");
        assert_eq!(
            t.computed(find(&doc, "p")).scroll_padding(),
            [LengthPct::Px(0.0); 4]
        );
    }

    #[test]
    fn scroll_inset_default_none_and_not_inherited() {
        use computed::LengthPct;
        // No scroll-* declared on the child even though parent sets it: NOT inherited.
        let (doc, t) = style(
            "<p><span>x</span></p>",
            "p { scroll-padding: 5px; scroll-margin: 7px }",
        );
        let span = t.computed(find(&doc, "span"));
        assert!(span.scroll_inset.is_none());
        assert_eq!(span.scroll_padding(), [LengthPct::Px(0.0); 4]);
        assert_eq!(span.scroll_margin(), [0.0; 4]);
        // Parent did get them.
        let p = t.computed(find(&doc, "p"));
        assert_eq!(p.scroll_padding(), [LengthPct::Px(5.0); 4]);
        assert_eq!(p.scroll_margin(), [7.0; 4]);
    }

    #[test]
    fn scrollbar_color_two_colors() {
        let (doc, t) = style("<p>x</p>", "p { scrollbar-color: red blue }");
        assert_eq!(
            t.computed(find(&doc, "p")).scrollbar_color,
            Some((red(), blue()))
        );
    }

    #[test]
    fn scrollbar_color_initial_is_none() {
        let (doc, t) = style("<p>x</p>", "p { width: 10px }");
        assert_eq!(t.computed(find(&doc, "p")).scrollbar_color, None);
    }

    #[test]
    fn scroll_snap_and_behavior_parse_and_store() {
        let (doc, t) = style(
            "<p>x</p>",
            "p { scroll-snap-type: y mandatory; scroll-snap-align: center; \
                 scroll-behavior: smooth }",
        );
        let c = t.computed(find(&doc, "p"));
        let snap = c.scroll_snap.as_ref().unwrap();
        assert_eq!(snap.snap_type.as_deref(), Some("y mandatory"));
        assert_eq!(snap.snap_align.as_deref(), Some("center"));
        assert_eq!(snap.behavior.as_deref(), Some("smooth"));
    }

    // --- E22-M3: hyphens + -webkit-line-clamp ---

    #[test]
    fn hyphens_values() {
        let (doc, t) = style("<p>x</p>", "p { hyphens: none }");
        assert_eq!(t.computed(find(&doc, "p")).hyphens, Hyphens::None);
        let (doc, t) = style("<p>x</p>", "p { hyphens: manual }");
        assert_eq!(t.computed(find(&doc, "p")).hyphens, Hyphens::Manual);
        let (doc, t) = style("<p>x</p>", "p { hyphens: auto }");
        assert_eq!(t.computed(find(&doc, "p")).hyphens, Hyphens::Auto);
        // initial is manual
        let (doc, t) = style("<p>x</p>", "");
        assert_eq!(t.computed(find(&doc, "p")).hyphens, Hyphens::Manual);
    }

    #[test]
    fn hyphens_inherited() {
        let (doc, t) = style("<p>a<span>b</span></p>", "p { hyphens: none }");
        // The child inherits hyphens from the parent.
        assert_eq!(t.computed(find(&doc, "span")).hyphens, Hyphens::None);
    }

    #[test]
    fn line_clamp_values() {
        let (doc, t) = style("<p>x</p>", "p { -webkit-line-clamp: 3 }");
        assert_eq!(t.computed(find(&doc, "p")).line_clamp.lines, Some(3));
        // Not for other boxes.
        assert!(t.computed(find(&doc, "p")).clamps().is_none());
        let (doc, t) = style("<p>x</p>", "p { line-clamp: 2 auto; line-clamp: 0 }");
        let s = t.computed(find(&doc, "p"));
        let clamp = s.clamps().unwrap();
        assert_eq!((clamp.lines, clamp.by_height, clamp.ending()), (Some(2), true, "\u{2026}"));
        assert_eq!(computed_text(s, "line-clamp").unwrap(), "2 auto");
        let (doc, t) = style("<p>x</p>", "p { -webkit-line-clamp: 3; -webkit-line-clamp: none }");
        assert!(t.computed(find(&doc, "p")).clamps().is_none());
    }

    #[test]
    fn line_clamp_not_inherited() {
        let (doc, t) = style("<p>a<span>b</span></p>", "p { -webkit-line-clamp: 2 }");
        // The child does not inherit line-clamp → stays at the initial None.
        assert_eq!(t.computed(find(&doc, "span")).line_clamp.lines, None);
    }

    // --- E2-M3: flex ---

    #[test]
    fn display_flex_and_inline_flex() {
        let (doc, t) = style("<div>x</div>", "div { display: flex }");
        assert_eq!(t.computed(find(&doc, "div")).display, Display::Flex);
        let (doc2, t2) = style("<div>x</div>", "div { display: inline-flex }");
        assert_eq!(t2.computed(find(&doc2, "div")).display, Display::InlineFlex);
    }

    #[test]
    fn flex_direction_and_bogus_default() {
        let (doc, t) = style("<div>x</div>", "div { flex-direction: column-reverse }");
        assert_eq!(
            t.computed(find(&doc, "div")).flex_direction,
            FlexDirection::ColumnReverse
        );
        // bogus → keeps initial Row.
        let (doc2, t2) = style("<div>x</div>", "div { flex-direction: sideways }");
        assert_eq!(
            t2.computed(find(&doc2, "div")).flex_direction,
            FlexDirection::Row
        );
    }

    #[test]
    fn flex_wrap_wrap_and_wrap_reverse() {
        let (doc, t) = style("<div>x</div>", "div { flex-wrap: wrap }");
        assert_eq!(t.computed(find(&doc, "div")).flex_wrap, FlexWrap::Wrap);
        let (doc2, t2) = style("<div>x</div>", "div { flex-wrap: wrap-reverse }");
        assert_eq!(t2.computed(find(&doc2, "div")).flex_wrap, FlexWrap::WrapReverse);
    }

    #[test]
    fn justify_content_values() {
        let (doc, t) = style("<div>x</div>", "div { justify-content: space-between }");
        assert_eq!(
            t.computed(find(&doc, "div")).justify_content,
            JustifyContent::SpaceBetween
        );
        let (doc2, t2) = style("<div>x</div>", "div { justify-content: space-evenly }");
        assert_eq!(
            t2.computed(find(&doc2, "div")).justify_content,
            JustifyContent::SpaceEvenly
        );
    }

    #[test]
    fn align_items_and_self() {
        let (doc, t) = style("<div>x</div>", "div { align-items: center }");
        assert_eq!(
            t.computed(find(&doc, "div")).align_items,
            AlignItems::Center
        );
        let (doc2, t2) = style("<div>x</div>", "div { align-self: flex-end }");
        assert_eq!(
            t2.computed(find(&doc2, "div")).align_self,
            AlignSelf::FlexEnd
        );
        // default align-self is Auto.
        let (doc3, t3) = style("<div>x</div>", "div { color: red }");
        assert_eq!(t3.computed(find(&doc3, "div")).align_self, AlignSelf::Auto);
    }

    #[test]
    fn flex_longhands() {
        let (doc, t) = style(
            "<div>x</div>",
            "div { flex-grow: 2; flex-shrink: 0; flex-basis: 100px }",
        );
        let d = t.computed(find(&doc, "div"));
        assert_eq!(d.flex_grow, 2.0);
        assert_eq!(d.flex_shrink, 0.0);
        assert_eq!(d.flex_basis, Length::Px(100.0));
        // defaults.
        let (doc2, t2) = style("<div>x</div>", "div { color: red }");
        let d2 = t2.computed(find(&doc2, "div"));
        assert_eq!(d2.flex_grow, 0.0);
        assert_eq!(d2.flex_shrink, 1.0);
        assert_eq!(d2.flex_basis, Length::Auto);
    }

    #[test]
    fn flex_shorthand_forms() {
        let (doc, t) = style("<div>x</div>", "div { flex: none }");
        let d = t.computed(find(&doc, "div"));
        assert_eq!(
            (d.flex_grow, d.flex_shrink, d.flex_basis.clone()),
            (0.0, 0.0, Length::Auto)
        );

        let (doc2, t2) = style("<div>x</div>", "div { flex: auto }");
        let d2 = t2.computed(find(&doc2, "div"));
        assert_eq!(
            (d2.flex_grow, d2.flex_shrink, d2.flex_basis.clone()),
            (1.0, 1.0, Length::Auto)
        );

        // single number = grow; omitted basis defaults to 0%.
        let (doc3, t3) = style("<div>x</div>", "div { flex: 1 }");
        let d3 = t3.computed(find(&doc3, "div"));
        assert_eq!(
            (d3.flex_grow, d3.flex_shrink, d3.flex_basis.clone()),
            (1.0, 1.0, Length::Percent(0.0))
        );

        let (doc4, t4) = style("<div>x</div>", "div { flex: 2 3 40px }");
        let d4 = t4.computed(find(&doc4, "div"));
        assert_eq!(
            (d4.flex_grow, d4.flex_shrink, d4.flex_basis.clone()),
            (2.0, 3.0, Length::Px(40.0))
        );
    }

    #[test]
    fn gap_shorthand_and_longhands() {
        let (doc, t) = style("<div>x</div>", "div { gap: 10px }");
        let d = t.computed(find(&doc, "div"));
        assert_eq!(d.row_gap, Length::Px(10.0));
        assert_eq!(d.column_gap, Length::Px(10.0));

        let (doc2, t2) = style("<div>x</div>", "div { gap: 5px 8px }");
        let d2 = t2.computed(find(&doc2, "div"));
        assert_eq!(d2.row_gap, Length::Px(5.0));
        assert_eq!(d2.column_gap, Length::Px(8.0));

        let (doc3, t3) = style("<div>x</div>", "div { column-gap: 12px }");
        let d3 = t3.computed(find(&doc3, "div"));
        assert_eq!(d3.row_gap, Length::Auto); // `normal`
        assert_eq!(d3.column_gap, Length::Px(12.0));
    }

    #[test]
    fn multicol_longhands_and_shorthands() {
        // longhands.
        let (doc, t) = style(
            "<div>x</div>",
            "div { column-count: 3; column-width: 200px; column-gap: 20px; \
             column-rule-width: 2px; column-rule-style: solid; column-rule-color: #f00 }",
        );
        let d = t.computed(find(&doc, "div"));
        assert_eq!(d.column_count, Some(3));
        assert_eq!(d.column_width, Some(Length::Px(200.0)));
        assert_eq!(d.column_gap, Length::Px(20.0));
        let rule = |d: &ComputedStyle| {
            let r = &d.gap_rules().rules[1];
            (*r.width.at(0, 1), *r.style.at(0, 1), d.rule_color(1, 0, 1))
        };
        assert_eq!(rule(d), (2.0, BorderStyle::Solid, red()));

        // `auto` keywords → None.
        let (doc2, t2) = style(
            "<div>x</div>",
            "div { column-count: auto; column-width: auto }",
        );
        let d2 = t2.computed(find(&doc2, "div"));
        assert_eq!(d2.column_count, None);
        assert_eq!(d2.column_width, None);

        // defaults.
        let (doc3, t3) = style("<div>x</div>", "div { color: red }");
        let d3 = t3.computed(find(&doc3, "div"));
        assert_eq!(d3.column_count, None);
        assert_eq!(d3.column_width, None);
        assert_eq!(rule(d3), (3.0, BorderStyle::None, d3.color));

        // `columns` shorthand: integer → count, length → width.
        let (doc4, t4) = style("<div>x</div>", "div { columns: 3 200px }");
        let d4 = t4.computed(find(&doc4, "div"));
        assert_eq!(d4.column_count, Some(3));
        assert_eq!(d4.column_width, Some(Length::Px(200.0)));

        // `columns: auto` resets both.
        let (doc5, t5) = style(
            "<div>x</div>",
            "div { column-count: 4; column-width: 50px; columns: auto }",
        );
        let d5 = t5.computed(find(&doc5, "div"));
        assert_eq!(d5.column_count, None);
        assert_eq!(d5.column_width, None);

        // `column-rule` shorthand: width || style || color, any order.
        let (doc6, t6) = style("<div>x</div>", "div { column-rule: 2px solid #f00 }");
        let d6 = t6.computed(find(&doc6, "div"));
        assert_eq!(rule(d6), (2.0, BorderStyle::Solid, red()));
    }

    // E66-M2: `column-span: all | none`.
    #[test]
    fn column_span_parsing() {
        let (doc, t) = style("<div>x</div>", "div { column-span: all }");
        assert_eq!(t.computed(find(&doc, "div")).column_span, ColumnSpan::All);

        // explicit none.
        let (doc2, t2) = style("<div>x</div>", "div { column-span: none }");
        assert_eq!(t2.computed(find(&doc2, "div")).column_span, ColumnSpan::None);

        // default.
        let (doc3, t3) = style("<div>x</div>", "div { color: red }");
        assert_eq!(t3.computed(find(&doc3, "div")).column_span, ColumnSpan::None);
    }

    // E142-M1
    #[test]
    fn overflow_clip_margin_parsing() {
        let of = |v: &str| {
            let (doc, t) = style("<div>x</div>", &format!("div {{ overflow-clip-margin: {v} }}"));
            t.computed(find(&doc, "div")).overflow_clip_margin
        };
        assert_eq!(of("3px"), (BgGeometryBox::PaddingBox, 3.0));
        assert_eq!(of("-2px content-box"), (BgGeometryBox::ContentBox, -2.0));
        assert_eq!(of("border-box"), (BgGeometryBox::BorderBox, 0.0));
        for wrong in ["margin-box", "1px 2px", "border-box content-box", "10%"] {
            assert_eq!(of(wrong), (BgGeometryBox::PaddingBox, 0.0), "{wrong}");
        }
    }

    // E142-M3
    #[test]
    fn break_parsing() {
        let of = |css: &str| {
            let (doc, t) = style("<div><p>x</div>", &format!("div {{ {css} }}"));
            let (d, p) = (t.computed(find(&doc, "div")), t.computed(find(&doc, "p")));
            (d.breaks, (p.orphans, p.widows), p.breaks)
        };
        let auto = (Break::Auto, Break::Auto, Break::Auto);
        assert_eq!(of(""), (auto, (2, 2), auto));
        let css = "break-before:column;break-after:avoid;page-break-inside:avoid;\
                   orphans:3;widows:0";
        assert_eq!(of(css), ((Break::Column, Break::Avoid, Break::Avoid), (3, 2), auto));
        assert_eq!(of("-webkit-column-break-before:always").0 .0, Break::Column);
        assert_eq!(of("break-inside:column;break-after:nonsense").0, auto);
    }

    // E66-M3: `column-fill: balance | auto`.
    #[test]
    fn column_fill_parsing() {
        let (doc, t) = style("<div>x</div>", "div { column-fill: auto }");
        assert_eq!(t.computed(find(&doc, "div")).column_fill, ColumnFill::Auto);

        // explicit balance.
        let (doc2, t2) = style("<div>x</div>", "div { column-fill: balance }");
        assert_eq!(
            t2.computed(find(&doc2, "div")).column_fill,
            ColumnFill::Balance
        );

        // default.
        let (doc3, t3) = style("<div>x</div>", "div { color: red }");
        assert_eq!(
            t3.computed(find(&doc3, "div")).column_fill,
            ColumnFill::Balance
        );
    }

    #[test]
    fn aspect_ratio_parsing() {
        // initial → None.
        let (doc0, t0) = style("<div>x</div>", "div { color: red }");
        assert_eq!(t0.computed(find(&doc0, "div")).aspect_ratio, None);

        // `<w>/<h>` ratio.
        let (doc, t) = style("<div>x</div>", "div { aspect-ratio: 16/9 }");
        let r = t.computed(find(&doc, "div")).aspect_ratio.unwrap();
        assert!((r - 16.0 / 9.0).abs() < 1e-6);

        // single `<number>`.
        let (doc2, t2) = style("<div>x</div>", "div { aspect-ratio: 1.5 }");
        assert_eq!(t2.computed(find(&doc2, "div")).aspect_ratio, Some(1.5));

        // `auto` → None.
        let (doc3, t3) = style("<div>x</div>", "div { aspect-ratio: auto }");
        assert_eq!(t3.computed(find(&doc3, "div")).aspect_ratio, None);

        // E119-M1: `auto <ratio>` keeps both; a zero term is `auto`.
        let (doc4, t4) = style("<div>x</div>", "div { aspect-ratio: 2/1 auto }");
        let c = t4.computed(find(&doc4, "div"));
        assert_eq!((c.aspect_ratio, c.aspect_ratio_auto), (Some(2.0), true));
        let (doc5, t5) = style("<div>x</div>", "div { aspect-ratio: 0 / 1 }");
        assert_eq!(t5.computed(find(&doc5, "div")).aspect_ratio, None);
    }

    // --- E2-M5: background gradient / border-radius / box-shadow / opacity ---

    fn gradient(html: &str, css: &str, tag: &str) -> LinearGradient {
        let (doc, t) = style(html, css);
        let layers = &t.computed(find(&doc, tag)).background_layers;
        match layers.first().map(|l| &l.image) {
            Some(BgImage::Gradient(g)) => g.clone(),
            other => panic!("expected one gradient layer, got {other:?}"),
        }
    }

    #[test]
    fn gradient_to_right_two_stops() {
        let g = gradient(
            "<div>x</div>",
            "div { background: linear-gradient(to right, red, blue) }",
            "div",
        );
        assert_eq!(g.angle_deg, 90.0);
        assert_eq!(g.stops.len(), 2);
        assert_eq!(g.stops[0].color, red());
        assert_eq!(g.stops[1].color, blue());
    }

    #[test]
    fn gradient_angle_deg() {
        let g = gradient(
            "<div>x</div>",
            "div { background: linear-gradient(45deg, #000, #fff) }",
            "div",
        );
        assert_eq!(g.angle_deg, 45.0);
        assert_eq!(g.stops.len(), 2);
    }

    #[test]
    fn gradient_default_direction_to_bottom() {
        let g = gradient(
            "<div>x</div>",
            "div { background: linear-gradient(red, lime, blue) }",
            "div",
        );
        assert_eq!(g.angle_deg, 180.0);
        assert_eq!(g.stops.len(), 3);
    }

    #[test]
    fn gradient_with_rgba_and_percent_stops() {
        let g = gradient(
            "<div>x</div>",
            "div { background: linear-gradient(90deg, rgba(255,0,0,0.5) 0%, blue 100%) }",
            "div",
        );
        assert_eq!(g.stops.len(), 2);
        assert_eq!(
            g.stops[0].color,
            Rgba {
                r: 255,
                g: 0,
                b: 0,
                a: 128
            }
        );
        assert_eq!(g.stops[0].pos, Some(GradientStopPos::Frac(0.0)));
        assert_eq!(g.stops[1].pos, Some(GradientStopPos::Frac(1.0)));
    }

    // E49-M2: a stop position may be a <length> (px) → `Px`, alongside `%`/auto.
    #[test]
    fn gradient_px_length_stops() {
        let g = gradient(
            "<div>x</div>",
            "div { background: linear-gradient(#000 0, #000 10px, #fff 10px, #fff 20px) }",
            "div",
        );
        assert_eq!(g.stops.len(), 4);
        assert_eq!(g.stops[0].pos, Some(GradientStopPos::Px(0.0)));
        assert_eq!(g.stops[1].pos, Some(GradientStopPos::Px(10.0)));
        assert_eq!(g.stops[2].pos, Some(GradientStopPos::Px(10.0)));
        assert_eq!(g.stops[3].pos, Some(GradientStopPos::Px(20.0)));
    }

    // E49-M2: the double-position form `color p1 p2` expands to two stops.
    #[test]
    fn gradient_double_position_stop() {
        let g = gradient(
            "<div>x</div>",
            "div { background: linear-gradient(#000 10px 20px, #fff) }",
            "div",
        );
        assert_eq!(g.stops.len(), 3);
        assert_eq!(g.stops[0].color, g.stops[1].color);
        assert_eq!(g.stops[0].pos, Some(GradientStopPos::Px(10.0)));
        assert_eq!(g.stops[1].pos, Some(GradientStopPos::Px(20.0)));
        assert_eq!(g.stops[2].pos, None);
    }

    // E49-M2: `rem` lengths resolve to px against the default 16px root.
    #[test]
    fn gradient_rem_length_stop() {
        let g = gradient(
            "<div>x</div>",
            "div { background: linear-gradient(#000 0, #fff 1rem) }",
            "div",
        );
        assert_eq!(g.stops.len(), 2);
        assert_eq!(g.stops[1].pos, Some(GradientStopPos::Px(16.0)));
    }

    // E48-M1: repeating gradients parse like their non-repeating forms but set
    // the `repeating` flag.
    #[test]
    fn repeating_linear_gradient_flag() {
        let plain = gradient(
            "<div>x</div>",
            "div { background: linear-gradient(90deg, #000, #fff) }",
            "div",
        );
        assert!(!plain.repeating, "non-repeating linear has repeating==false");

        let rep = gradient(
            "<div>x</div>",
            "div { background: repeating-linear-gradient(90deg, #000 0%, #fff 20%) }",
            "div",
        );
        assert!(rep.repeating, "repeating-linear has repeating==true");
        assert_eq!(rep.angle_deg, 90.0);
        assert_eq!(rep.stops.len(), 2);
    }

    #[test]
    fn repeating_radial_and_conic_gradient_flag() {
        let (doc, t) = style(
            "<div>x</div>",
            "div { background: repeating-radial-gradient(#000 0%, #fff 25%) }",
        );
        match &t.computed(find(&doc, "div")).background_layers[0].image {
            BgImage::Radial(g) => assert!(g.repeating, "repeating-radial flag set"),
            other => panic!("expected radial, got {other:?}"),
        }

        let (doc2, t2) = style(
            "<div>x</div>",
            "div { background: repeating-conic-gradient(#000 0%, #fff 25%) }",
        );
        match &t2.computed(find(&doc2, "div")).background_layers[0].image {
            BgImage::Conic(g) => assert!(g.repeating, "repeating-conic flag set"),
            other => panic!("expected conic, got {other:?}"),
        }
    }

    #[test]
    fn background_solid_no_regression() {
        let (doc, t) = style("<div>x</div>", "div { background: red }");
        let s = t.computed(find(&doc, "div"));
        assert_eq!(s.background_color, red());
        assert!(s.background_layers.is_empty());
    }

    // --- E16-M2: background layers (image/size/position/repeat) ---

    #[test]
    fn bg_image_url_strips_quotes() {
        let (doc, t) = style("<div>x</div>", "div { background-image: url(\"a.png\") }");
        let layers = &t.computed(find(&doc, "div")).background_layers;
        assert_eq!(layers.len(), 1);
        assert_eq!(layers[0].image, BgImage::Url("a.png".into()));
        // Defaults.
        assert_eq!(layers[0].size, BgSize::Auto);
        assert_eq!(layers[0].repeat, BgRepeat::Repeat);
        assert_eq!(
            layers[0].position,
            (LengthPct::Percent(0.0), LengthPct::Percent(0.0))
        );
    }

    #[test]
    fn bg_multiple_layers_with_longhands() {
        let (doc, t) = style(
            "<div>x</div>",
            "div { background-image: url(a.png), linear-gradient(red, blue); \
             background-size: cover, 50% auto; \
             background-repeat: no-repeat, repeat-x; \
             background-position: 10px 20px, center }",
        );
        let l = &t.computed(find(&doc, "div")).background_layers;
        assert_eq!(l.len(), 2);
        assert_eq!(l[0].image, BgImage::Url("a.png".into()));
        assert!(matches!(l[1].image, BgImage::Gradient(_)));
        assert_eq!(l[0].size, BgSize::Cover);
        assert_eq!(
            l[1].size,
            BgSize::Explicit(BgSizeAxis::Length(LengthPct::Percent(50.0)), BgSizeAxis::Auto)
        );
        assert_eq!(l[0].repeat, BgRepeat::NoRepeat);
        assert_eq!(l[1].repeat, BgRepeat::RepeatX);
        assert_eq!(l[0].position, (LengthPct::Px(10.0), LengthPct::Px(20.0)));
        assert_eq!(
            l[1].position,
            (LengthPct::Percent(50.0), LengthPct::Percent(50.0))
        );
    }

    // E49-M3: axis-aware `<position>` keyword parsing for background-position.
    #[test]
    fn bg_position_axis_aware() {
        let bgpos = |decl: &str| {
            let css = format!("div {{ background-image: url(a.png); background-position: {decl} }}");
            let (doc, t) = style("<div>x</div>", &css);
            t.computed(find(&doc, "div")).background_layers[0].position
        };
        // keyword pair, any order → same axis assignment.
        assert_eq!(
            bgpos("bottom right"),
            (LengthPct::Percent(100.0), LengthPct::Percent(100.0))
        );
        assert_eq!(
            bgpos("right bottom"),
            (LengthPct::Percent(100.0), LengthPct::Percent(100.0))
        );
        // `center top` → x = center, y = top.
        assert_eq!(
            bgpos("center top"),
            (LengthPct::Percent(50.0), LengthPct::Percent(0.0))
        );
        // single keyword resolves on its own axis, other = center.
        assert_eq!(
            bgpos("top"),
            (LengthPct::Percent(50.0), LengthPct::Percent(0.0))
        );
        assert_eq!(
            bgpos("left"),
            (LengthPct::Percent(0.0), LengthPct::Percent(50.0))
        );
        assert_eq!(
            bgpos("right"),
            (LengthPct::Percent(100.0), LengthPct::Percent(50.0))
        );
        assert_eq!(
            bgpos("center"),
            (LengthPct::Percent(50.0), LengthPct::Percent(50.0))
        );
        // two lengths map positionally (first = x, second = y).
        assert_eq!(bgpos("10px 20px"), (LengthPct::Px(10.0), LengthPct::Px(20.0)));
    }

    // E47-M1: background-origin / background-clip
    #[test]
    fn bg_origin_clip_defaults() {
        let (doc, t) = style(
            "<div>x</div>",
            "div { background-image: url(a.png) }",
        );
        let l = &t.computed(find(&doc, "div")).background_layers;
        assert_eq!(l[0].origin, computed::BgGeometryBox::PaddingBox);
        assert_eq!(l[0].clip, computed::BgGeometryBox::BorderBox);
    }

    // E108-M9: one axis at a time, over the list there is.
    #[test]
    fn bg_position_axes() {
        use LengthPct::{Calc, Percent, Px};
        let css = "div { background: url(a.png) 1px 2px, url(b.png) 3px 4px; background-position-x: right 5px; \
                   background-position-y: bottom, 6px }";
        let (doc, t) = style("<div>x</div>", css);
        let l = &t.computed(find(&doc, "div")).background_layers;
        let right = Calc { px: -5.0, percent: 100.0 };
        assert_eq!((l[0].position, l[1].position), ((right, Percent(100.0)), (right, Px(6.0))));
    }

    // E47-M1
    #[test]
    fn bg_origin_clip_parse_per_layer() {
        let (doc, t) = style(
            "<div>x</div>",
            "div { background-image: url(a.png), url(b.png); \
             background-origin: padding-box, content-box; \
             background-clip: content-box, padding-box }",
        );
        let l = &t.computed(find(&doc, "div")).background_layers;
        assert_eq!(l[0].origin, computed::BgGeometryBox::PaddingBox);
        assert_eq!(l[1].origin, computed::BgGeometryBox::ContentBox);
        assert_eq!(l[0].clip, computed::BgGeometryBox::ContentBox);
        assert_eq!(l[1].clip, computed::BgGeometryBox::PaddingBox);
    }

    // E47-M1: a single value cycles across all layers (like the other longhands).
    #[test]
    fn bg_clip_value_cycles_across_layers() {
        let (doc, t) = style(
            "<div>x</div>",
            "div { background-image: url(a.png), url(b.png); \
             background-clip: content-box }",
        );
        let l = &t.computed(find(&doc, "div")).background_layers;
        assert_eq!(l[0].clip, computed::BgGeometryBox::ContentBox);
        assert_eq!(l[1].clip, computed::BgGeometryBox::ContentBox);
    }

    // E47-M2: background-attachment parse + store (per layer, cyclic).
    #[test]
    fn bg_attachment_parse_per_layer() {
        let (doc, t) = style(
            "<div>x</div>",
            "div { background-image: url(a.png), url(b.png); \
             background-attachment: fixed, local }",
        );
        let l = &t.computed(find(&doc, "div")).background_layers;
        assert_eq!(l[0].attachment, computed::BgAttachment::Fixed);
        assert_eq!(l[1].attachment, computed::BgAttachment::Local);
    }

    // E47-M2: default attachment is `scroll`.
    #[test]
    fn bg_attachment_default_scroll() {
        let (doc, t) = style("<div>x</div>", "div { background-image: url(a.png) }");
        let l = &t.computed(find(&doc, "div")).background_layers;
        assert_eq!(l[0].attachment, computed::BgAttachment::Scroll);
    }

    // E47-M2: background-clip: text → Text variant (color clip + layer clip).
    #[test]
    fn bg_clip_text_parse() {
        let (doc, t) = style(
            "<div>x</div>",
            "div { background-image: url(a.png); background-clip: text }",
        );
        let c = t.computed(find(&doc, "div"));
        assert_eq!(c.background_color_clip, computed::BgGeometryBox::Text);
        assert_eq!(c.background_layers[0].clip, computed::BgGeometryBox::Text);
    }

    // E47-M2: `-webkit-background-clip: text` is an alias for background-clip.
    #[test]
    fn webkit_bg_clip_text_alias() {
        let (doc, t) = style(
            "<div>x</div>",
            "div { background-image: url(a.png); -webkit-background-clip: text }",
        );
        let c = t.computed(find(&doc, "div"));
        assert_eq!(c.background_color_clip, computed::BgGeometryBox::Text);
        assert_eq!(c.background_layers[0].clip, computed::BgGeometryBox::Text);
    }

    /// E108-M7: an image declared after the lists, as in a `style` attribute.
    #[test]
    fn a_later_background_image_keeps_the_lists() {
        let css = "i { background-size: cover; background-repeat: no-repeat }
            b { background: no-repeat center / contain }
            u { background-size: cover; background: red }";
        let tags = ["i", "b", "u"].map(|t| format!("<{t} style='background-image: url(a.png)'>x</{t}>"));
        let (doc, t) = style(&tags.concat(), css);
        let layer = |tag| t.computed(find(&doc, tag)).background_layers[0].clone();
        assert_eq!((layer("i").size, layer("i").repeat), (BgSize::Cover, BgRepeat::NoRepeat));
        assert_eq!((layer("b").size, layer("b").repeat), (BgSize::Contain, BgRepeat::NoRepeat));
        assert_eq!(layer("b").position, (LengthPct::Percent(50.0), LengthPct::Percent(50.0)));
        assert_eq!((layer("u").size, layer("u").repeat), (BgSize::Auto, BgRepeat::Repeat));
    }

    /// E108-M7
    #[test]
    fn calc_gives_numbers() {
        let css = "p { line-height: calc(1 + .3); flex-grow: calc(6 / 2); z-index: calc(1 + 1) }
            b { line-height: calc(100% + 4px); font-size: 10px }";
        let (doc, t) = style("<p>x</p><b>x</b>", css);
        let p = t.computed(find(&doc, "p"));
        assert_eq!((p.line_height, p.flex_grow, p.z_index), (LineHeight::Number(1.3), 3.0, Some(2)));
        assert_eq!(t.computed(find(&doc, "b")).line_height, LineHeight::Px(14.0));
    }

    #[test]
    fn bg_size_value_cycles_across_layers() {
        // One size value applies to all layers (`i % len`).
        let (doc, t) = style(
            "<div>x</div>",
            "div { background-image: url(a.png), url(b.png); \
             background-size: contain }",
        );
        let l = &t.computed(find(&doc, "div")).background_layers;
        assert_eq!(l.len(), 2);
        assert_eq!(l[0].size, BgSize::Contain);
        assert_eq!(l[1].size, BgSize::Contain);
    }

    #[test]
    fn bg_shorthand_gradient_is_one_layer_transparent_color() {
        let (doc, t) = style(
            "<div>x</div>",
            "div { background: linear-gradient(red, blue) }",
        );
        let s = t.computed(find(&doc, "div"));
        assert_eq!(
            s.background_color,
            Rgba {
                r: 0,
                g: 0,
                b: 0,
                a: 0
            }
        );
        assert_eq!(s.background_layers.len(), 1);
        assert!(matches!(s.background_layers[0].image, BgImage::Gradient(_)));
    }

    #[test]
    fn border_radius_shorthand_forms() {
        let (doc, t) = style("<div>x</div>", "div { border-radius: 8px }");
        assert_eq!(t.computed(find(&doc, "div")).border_radius, [8.0; 4]);
        let (doc2, t2) = style("<div>x</div>", "div { border-radius: 1px 2px }");
        assert_eq!(
            t2.computed(find(&doc2, "div")).border_radius,
            [1.0, 2.0, 1.0, 2.0]
        );
        let (doc3, t3) = style("<div>x</div>", "div { border-radius: 1px 2px 3px }");
        assert_eq!(
            t3.computed(find(&doc3, "div")).border_radius,
            [1.0, 2.0, 3.0, 2.0]
        );
        let (doc4, t4) = style("<div>x</div>", "div { border-radius: 1px 2px 3px 4px }");
        assert_eq!(
            t4.computed(find(&doc4, "div")).border_radius,
            [1.0, 2.0, 3.0, 4.0]
        );
    }

    #[test]
    fn box_shadow_forms() {
        let (doc, t) = style("<div>x</div>", "div { box-shadow: 2px 3px 4px 1px #000 }");
        assert_eq!(
            t.computed(find(&doc, "div")).box_shadow,
            vec![BoxShadow {
                offset_x: 2.0,
                offset_y: 3.0,
                blur: 4.0,
                spread: 1.0,
                color: black(),
                inset: false
            }]
        );
        let (doc2, t2) = style("<div>x</div>", "div { box-shadow: 2px 2px red }");
        let s = t2.computed(find(&doc2, "div")).box_shadow[0];
        assert_eq!((s.blur, s.spread), (0.0, 0.0));
        assert_eq!(s.color, red());
        let (doc3, t3) = style("<div>x</div>", "div { box-shadow: none }");
        assert!(t3.computed(find(&doc3, "div")).box_shadow.is_empty());
    }

    // --- E16-M3: radial/conic gradients, text-shadow, outline ---

    #[test]
    fn radial_gradient_parses_to_radial_with_stops() {
        let (doc, t) = style(
            "<div>x</div>",
            "div { background: radial-gradient(circle at center, red, lime, blue) }",
        );
        let layers = &t.computed(find(&doc, "div")).background_layers;
        match layers.first().map(|l| &l.image) {
            Some(BgImage::Radial(g)) => {
                assert_eq!(g.stops.len(), 3);
                assert_eq!(g.stops[0].color, red());
                assert_eq!(g.stops[2].color, blue());
            }
            other => panic!("expected a radial gradient, got {other:?}"),
        }
    }

    #[test]
    fn conic_gradient_parses_with_from_deg() {
        let (doc, t) = style(
            "<div>x</div>",
            "div { background: conic-gradient(from 90deg, red, blue) }",
        );
        let layers = &t.computed(find(&doc, "div")).background_layers;
        match layers.first().map(|l| &l.image) {
            Some(BgImage::Conic(g)) => {
                assert_eq!(g.from_deg, 90.0);
                assert_eq!(g.stops.len(), 2);
                assert_eq!(g.stops[0].color, red());
            }
            other => panic!("expected a conic gradient, got {other:?}"),
        }
        // No `from` prefix → default 0deg.
        let (doc2, t2) = style(
            "<div>x</div>",
            "div { background: conic-gradient(red, blue) }",
        );
        match t2
            .computed(find(&doc2, "div"))
            .background_layers
            .first()
            .map(|l| &l.image)
        {
            Some(BgImage::Conic(g)) => assert_eq!(g.from_deg, 0.0),
            other => panic!("expected a conic gradient, got {other:?}"),
        }
    }

    /// E108-M4
    #[test]
    fn gradient_stops_may_have_spaces() {
        let css = "p { background: linear-gradient(rgb(255, 0, 0), rgb(0 0 255 / 100%) 50% 60%) }";
        let (doc, t) = style("<p>x</p>", css);
        let layers = format!("{:?}", t.computed(find(&doc, "p")).background_layers);
        assert_eq!(layers.matches("GradientStop {").count(), 3, "{layers}");
    }

    /// E108-M4
    #[test]
    fn current_color_is_the_color_of_the_element() {
        let css = "div { color: #00f; --c: currentColor }
            p { background-color: CurrentColor; border: 1px solid #f00; border-left-color: currentcolor;
                box-shadow: 1px 1px; outline: 1px solid; text-shadow: 1px 1px; color: #0f0 }
            b { color: #f00; color: currentColor; background: var(--c);
                border-color: color-mix(in srgb, currentColor 50%, #000) }";
        let (doc, t) = style("<div><p>x</p><b>x</b></div>", css);
        let rgb = |r, g, b| Rgba { r, g, b, a: 255 };
        let (p, green) = (t.computed(find(&doc, "p")), rgb(0, 255, 0));
        assert_eq!(p.background_color, green);
        assert_eq!(p.border_color, [rgb(255, 0, 0), rgb(255, 0, 0), rgb(255, 0, 0), green]);
        assert_eq!((p.box_shadow[0].color, p.text_shadow[0].color, p.outline.color), (green, green, green));
        let b = t.computed(find(&doc, "b"));
        assert_eq!((b.color, b.background_color), (blue(), blue()));
        assert_eq!(b.border_color[0], rgb(0, 0, 128));
    }

    #[test]
    fn text_shadow_parses_and_is_inherited() {
        let (doc, t) = style(
            "<div><p>x</p></div>",
            "div { text-shadow: 2px 3px 4px #0000ff }",
        );
        let d = t.computed(find(&doc, "div"));
        assert_eq!(
            d.text_shadow,
            vec![TextShadow {
                offset_x: 2.0,
                offset_y: 3.0,
                blur: 4.0,
                color: blue()
            }]
        );
        // Inherited: the child <p> with no text-shadow gets the parent's.
        let p = t.computed(find(&doc, "p"));
        assert_eq!(p.text_shadow, d.text_shadow);
    }

    #[test]
    fn outline_shorthand_and_longhands_parse() {
        let (doc, t) = style(
            "<div>x</div>",
            "div { outline: 3px dashed #ff0000; outline-offset: 5px }",
        );
        let o = t.computed(find(&doc, "div")).outline;
        assert_eq!(o.width, 3.0);
        assert_eq!(o.style, BorderStyle::Dashed);
        assert_eq!(o.color, red());
        assert_eq!(o.offset, 5.0);

        // Longhands + medium keyword width.
        let (doc2, t2) = style(
            "<div>x</div>",
            "div { outline-width: medium; outline-style: solid; outline-color: #0000ff }",
        );
        let o2 = t2.computed(find(&doc2, "div")).outline;
        assert_eq!(o2.width, 3.0);
        assert_eq!(o2.style, BorderStyle::Solid);
        assert_eq!(o2.color, blue());
    }

    #[test]
    fn outline_not_inherited() {
        let (doc, t) = style("<div><p>x</p></div>", "div { outline: 2px solid #ff0000 }");
        let p = t.computed(find(&doc, "p")).outline;
        assert_eq!(p.width, 0.0);
        assert_eq!(p.style, BorderStyle::None);
    }

    #[test]
    fn opacity_clamps() {
        let (doc, t) = style("<div>x</div>", "div { opacity: 0.5 }");
        assert_eq!(t.computed(find(&doc, "div")).opacity, 0.5);
        let (doc2, t2) = style("<div>x</div>", "div { opacity: 2 }");
        assert_eq!(t2.computed(find(&doc2, "div")).opacity, 1.0);
        let (doc3, t3) = style("<div>x</div>", "div { opacity: -1 }");
        assert_eq!(t3.computed(find(&doc3, "div")).opacity, 0.0);
    }

    #[test]
    fn visual_effects_not_inherited() {
        let (doc, t) = style(
            "<div><p>x</p></div>",
            "div { border-radius: 10px; opacity: 0.5; box-shadow: 1px 1px #000; \
             background: linear-gradient(red, blue) }",
        );
        let p = t.computed(find(&doc, "p"));
        assert_eq!(p.border_radius, [0.0; 4]);
        assert_eq!(p.opacity, 1.0);
        assert!(p.box_shadow.is_empty());
        assert_eq!(
            p.background_color,
            Rgba {
                r: 0,
                g: 0,
                b: 0,
                a: 0
            }
        );
        assert!(p.background_layers.is_empty());
    }

    #[test]
    fn flex_props_not_inherited() {
        let (doc, t) = style(
            "<div><p>x</p></div>",
            "div { display: flex; flex-grow: 3; align-items: center; gap: 10px }",
        );
        let p = t.computed(find(&doc, "p"));
        assert_eq!(p.flex_grow, 0.0);
        assert_eq!(p.align_items, AlignItems::Normal);
        assert_eq!(p.row_gap, Length::Auto);
        assert_ne!(p.display, Display::Flex);
    }

    // --- E5-M1: grid ---

    #[test]
    fn display_grid_and_inline_grid() {
        let (doc, t) = style("<div>x</div>", "div { display: grid }");
        assert_eq!(t.computed(find(&doc, "div")).display, Display::Grid);
        let (doc2, t2) = style("<div>x</div>", "div { display: inline-grid }");
        assert_eq!(t2.computed(find(&doc2, "div")).display, Display::InlineGrid);
    }

    #[test]
    fn grid_template_columns_px() {
        use TrackSize::*;
        let (doc, t) = style("<div>x</div>", "div { grid-template-columns: 100px 100px }");
        assert_eq!(
            t.computed(find(&doc, "div")).grid_template_columns,
            vec![Px(100.0), Px(100.0)]
        );
    }

    #[test]
    fn grid_template_columns_fr() {
        use TrackSize::*;
        let (doc, t) = style("<div>x</div>", "div { grid-template-columns: 1fr 1fr 1fr }");
        assert_eq!(
            t.computed(find(&doc, "div")).grid_template_columns,
            vec![Fr(1.0), Fr(1.0), Fr(1.0)]
        );
    }

    #[test]
    fn grid_template_columns_repeat() {
        use TrackSize::*;
        let (doc, t) = style(
            "<div>x</div>",
            "div { grid-template-columns: repeat(3, 1fr) }",
        );
        assert_eq!(
            t.computed(find(&doc, "div")).grid_template_columns,
            vec![Fr(1.0), Fr(1.0), Fr(1.0)]
        );
    }

    #[test]
    fn grid_template_columns_repeat_multi() {
        use TrackSize::*;
        let (doc, t) = style(
            "<div>x</div>",
            "div { grid-template-columns: repeat(2, 100px 1fr) }",
        );
        assert_eq!(
            t.computed(find(&doc, "div")).grid_template_columns,
            vec![Px(100.0), Fr(1.0), Px(100.0), Fr(1.0)]
        );
    }

    #[test]
    fn grid_template_columns_mixed() {
        use TrackSize::*;
        let (doc, t) = style(
            "<div>x</div>",
            "div { grid-template-columns: 100px 1fr auto }",
        );
        assert_eq!(
            t.computed(find(&doc, "div")).grid_template_columns,
            vec![Px(100.0), Fr(1.0), Auto]
        );
    }

    // E50-M1
    #[test]
    fn grid_template_columns_minmax_fr() {
        use MinMaxSize as MM;
        use TrackSize::*;
        let (doc, t) = style(
            "<div>x</div>",
            "div { grid-template-columns: minmax(100px, 1fr) 1fr }",
        );
        assert_eq!(
            t.computed(find(&doc, "div")).grid_template_columns,
            vec![MinMax(MM::Px(100.0), MM::Fr(1.0)), Fr(1.0)]
        );
    }

    // E50-M1
    #[test]
    fn grid_template_columns_minmax_fixed() {
        use MinMaxSize as MM;
        use TrackSize::*;
        let (doc, t) = style(
            "<div>x</div>",
            "div { grid-template-columns: minmax(50px, 80px) }",
        );
        assert_eq!(
            t.computed(find(&doc, "div")).grid_template_columns,
            vec![MinMax(MM::Px(50.0), MM::Px(80.0))]
        );
    }

    // E50-M2
    #[test]
    fn grid_template_columns_intrinsic_keywords() {
        use TrackSize::*;
        let (doc, t) = style(
            "<div>x</div>",
            "div { grid-template-columns: max-content min-content }",
        );
        assert_eq!(
            t.computed(find(&doc, "div")).grid_template_columns,
            vec![MaxContent, MinContent]
        );
    }

    // E50-M2
    #[test]
    fn grid_template_columns_fit_content() {
        use TrackSize::*;
        let (doc, t) = style(
            "<div>x</div>",
            "div { grid-template-columns: fit-content(60px) 1fr }",
        );
        assert_eq!(
            t.computed(find(&doc, "div")).grid_template_columns,
            vec![FitContent(MinMaxSize::Px(60.0)), Fr(1.0)]
        );
    }

    // E50-M2
    #[test]
    fn grid_template_columns_minmax_intrinsic_bound() {
        use MinMaxSize as MM;
        use TrackSize::*;
        let (doc, t) = style(
            "<div>x</div>",
            "div { grid-template-columns: minmax(min-content, max-content) }",
        );
        assert_eq!(
            t.computed(find(&doc, "div")).grid_template_columns,
            vec![MinMax(MM::MinContent, MM::MaxContent)]
        );
    }

    // E50-M3: auto-fill is now captured as a deferred auto-repeat (count
    // computed at layout time), with no fixed leading tracks.
    #[test]
    fn grid_template_auto_fill_parsed() {
        let (doc, t) = style(
            "<div>x</div>",
            "div { grid-template-columns: repeat(auto-fill, 100px) }",
        );
        let c = t.computed(find(&doc, "div"));
        assert!(c.grid_template_columns.is_empty());
        assert_eq!(
            c.grid_template_columns_autorepeat,
            Some(GridAutoRepeat {
                kind: AutoRepeatKind::AutoFill,
                tracks: vec![TrackSize::Px(100.0)],
                at: 0
            })
        );
    }

    // E50-M3
    #[test]
    fn grid_template_auto_fit_parsed() {
        let (doc, t) = style(
            "<div>x</div>",
            "div { grid-template-columns: repeat(auto-fit, 80px) }",
        );
        assert_eq!(
            t.computed(find(&doc, "div"))
                .grid_template_columns_autorepeat.clone(),
            Some(GridAutoRepeat {
                kind: AutoRepeatKind::AutoFit,
                tracks: vec![TrackSize::Px(80.0)],
                at: 0
            })
        );
    }

    // E50-M3
    #[test]
    fn grid_auto_flow_dense_flag() {
        let (doc, t) = style("<div>x</div>", "div { grid-auto-flow: row dense }");
        assert!(t.computed(find(&doc, "div")).grid_auto_flow_dense);
        let (doc2, t2) = style("<div>x</div>", "div { grid-auto-flow: row }");
        assert!(!t2.computed(find(&doc2, "div")).grid_auto_flow_dense);
    }

    #[test]
    fn grid_template_rows_none() {
        let (doc, t) = style("<div>x</div>", "div { grid-template-rows: none }");
        assert!(t.computed(find(&doc, "div")).grid_template_rows.is_empty());
    }

    #[test]
    fn grid_column_range() {
        use GridPlacement::*;
        let (doc, t) = style("<div>x</div>", "div { grid-column: 1 / 3 }");
        assert_eq!(
            t.computed(find(&doc, "div")).grid_column,
            GridLine {
                start: Line(1),
                end: Line(3)
            }
        );
    }

    #[test]
    fn grid_column_span() {
        use GridPlacement::*;
        let (doc, t) = style("<div>x</div>", "div { grid-column: span 2 }");
        assert_eq!(
            t.computed(find(&doc, "div")).grid_column,
            GridLine {
                start: Span(2),
                end: Auto
            }
        );
    }

    #[test]
    fn grid_row_single_and_negative() {
        use GridPlacement::*;
        let (doc, t) = style("<div>x</div>", "div { grid-row: 2 }");
        assert_eq!(
            t.computed(find(&doc, "div")).grid_row,
            GridLine {
                start: Line(2),
                end: Auto
            }
        );
        let (doc2, t2) = style("<div>x</div>", "div { grid-column: -1 }");
        assert_eq!(
            t2.computed(find(&doc2, "div")).grid_column,
            GridLine {
                start: Line(-1),
                end: Auto
            }
        );
    }

    #[test]
    fn grid_column_longhands() {
        use GridPlacement::*;
        let (doc, t) = style(
            "<div>x</div>",
            "div { grid-column-start: 2; grid-column-end: 4 }",
        );
        assert_eq!(
            t.computed(find(&doc, "div")).grid_column,
            GridLine {
                start: Line(2),
                end: Line(4)
            }
        );
    }

    #[test]
    fn grid_props_not_inherited() {
        let (doc, t) = style(
            "<div><p>x</p></div>",
            "div { display: grid; grid-template-columns: 1fr 1fr; grid-column: 1 / 3 }",
        );
        let p = t.computed(find(&doc, "p"));
        assert!(p.grid_template_columns.is_empty());
        assert_eq!(p.grid_column, GridLine::AUTO);
        assert_ne!(p.display, Display::Grid);
    }

    // --- E5-M2: grid alignment + named areas ---

    #[test]
    fn grid_justify_items_values() {
        let cases = [
            ("center", AlignItems::Center),
            ("start", AlignItems::Start),
            ("end", AlignItems::End),
            ("left", AlignItems::Left),
            ("self-end", AlignItems::SelfEnd),
            ("right", AlignItems::Right),
        ];
        for (kw, expect) in cases {
            let (doc, t) = style("<div>x</div>", &format!("div {{ justify-items: {kw} }}"));
            assert_eq!(t.computed(find(&doc, "div")).justify_items, expect);
        }
    }

    /// E202-M3: a line has no left in `align-*`.
    #[test]
    fn align_self_left_is_not_a_value() {
        let (doc, t) = style("<div>x</div>", "div { align-self: self-start; align-self: left }");
        assert_eq!(t.computed(find(&doc, "div")).align_self, AlignSelf::SelfStart);
    }

    #[test]
    fn grid_align_items_end_on_grid() {
        let (doc, t) = style("<div>x</div>", "div { align-items: end }");
        assert_eq!(
            t.computed(find(&doc, "div")).align_items,
            AlignItems::End
        );
    }

    #[test]
    fn grid_justify_self_and_align_self() {
        let (doc, t) = style("<div>x</div>", "div { justify-self: stretch }");
        assert_eq!(
            t.computed(find(&doc, "div")).justify_self,
            AlignSelf::Stretch
        );
        let (doc2, t2) = style("<div>x</div>", "div {}");
        assert_eq!(
            t2.computed(find(&doc2, "div")).justify_self,
            AlignSelf::Auto
        );
        let (doc3, t3) = style("<div>x</div>", "div { align-self: center }");
        assert_eq!(
            t3.computed(find(&doc3, "div")).align_self,
            AlignSelf::Center
        );
    }

    #[test]
    fn grid_align_content_values() {
        let (doc, t) = style("<div>x</div>", "div { align-content: space-between }");
        assert_eq!(
            t.computed(find(&doc, "div")).align_content,
            JustifyContent::SpaceBetween
        );
        let (doc2, t2) = style("<div>x</div>", "div { align-content: center }");
        assert_eq!(
            t2.computed(find(&doc2, "div")).align_content,
            JustifyContent::Center
        );
    }

    #[test]
    fn grid_template_areas_basic() {
        let (doc, t) = style(
            "<div>x</div>",
            "div { grid-template-areas: \"a a\" \"b c\" }",
        );
        assert_eq!(
            t.computed(find(&doc, "div")).grid_template_areas,
            vec![
                vec!["a".to_string(), "a".to_string()],
                vec!["b".to_string(), "c".to_string()],
            ]
        );
    }

    #[test]
    fn grid_template_areas_dot_and_none() {
        let (doc, t) = style(
            "<div>x</div>",
            "div { grid-template-areas: \"h h\" \". ..\" \"f f\" }",
        );
        let c = t.computed(find(&doc, "div"));
        assert_eq!(c.grid_template_areas[1], [".", "."]);
        let (doc2, t2) = style("<div>x</div>", "div { grid-template-areas: none }");
        assert!(t2
            .computed(find(&doc2, "div"))
            .grid_template_areas
            .is_empty());
    }

    #[test]
    fn grid_area_name_form() {
        let (doc, t) = style("<div>x</div>", "div { grid-area: header }");
        let c = t.computed(find(&doc, "div"));
        let side = GridPlacement::Named { name: LineName::new("header"), nth: 0, span: false };
        assert_eq!(c.grid_row, GridLine { start: side, end: side });
        assert_eq!(c.grid_column, c.grid_row);
    }

    #[test]
    fn grid_area_four_line_form() {
        use GridPlacement::*;
        let (doc, t) = style("<div>x</div>", "div { grid-area: 1 / 2 / 3 / 4 }");
        let c = t.computed(find(&doc, "div"));
        assert_eq!(
            c.grid_row,
            GridLine {
                start: Line(1),
                end: Line(3)
            }
        );
        assert_eq!(
            c.grid_column,
            GridLine {
                start: Line(2),
                end: Line(4)
            }
        );
    }

    #[test]
    fn grid_align_props_not_inherited() {
        let (doc, t) = style(
            "<div><p>x</p></div>",
            "div { display: grid; justify-items: center; \
             grid-template-areas: \"a a\"; grid-area: foo }",
        );
        let p = t.computed(find(&doc, "p"));
        assert_eq!(p.justify_items, AlignItems::Normal);
        assert_eq!(p.grid_row, GridLine::AUTO);
        assert!(p.grid_template_areas.is_empty());
    }

    // --- E5-M3: 2D transforms ---

    use computed::{LengthPct, TransformFn};

    fn xform(html: &str, css: &str, tag: &str) -> Vec<TransformFn> {
        let (doc, t) = style(html, css);
        t.computed(find(&doc, tag)).transform.clone()
    }

    #[test]
    fn transform_translate_two_and_axis() {
        let f = xform(
            "<div>x</div>",
            "div { transform: translate(20px, 10px) }",
            "div",
        );
        assert_eq!(
            f,
            vec![TransformFn::Translate(
                LengthPct::Px(20.0),
                LengthPct::Px(10.0)
            )]
        );
        let fx = xform("<div>x</div>", "div { transform: translateX(5px) }", "div");
        assert_eq!(
            fx,
            vec![TransformFn::Translate(
                LengthPct::Px(5.0),
                LengthPct::Px(0.0)
            )]
        );
        let fy = xform("<div>x</div>", "div { transform: translateY(5px) }", "div");
        assert_eq!(
            fy,
            vec![TransformFn::Translate(
                LengthPct::Px(0.0),
                LengthPct::Px(5.0)
            )]
        );
    }

    #[test]
    fn transform_translate_percent() {
        let f = xform(
            "<div>x</div>",
            "div { transform: translate(50%, 100%) }",
            "div",
        );
        assert_eq!(
            f,
            vec![TransformFn::Translate(
                LengthPct::Percent(50.0),
                LengthPct::Percent(100.0)
            )]
        );
    }

    #[test]
    fn transform_scale_forms() {
        assert_eq!(
            xform("<div>x</div>", "div { transform: scale(2) }", "div"),
            vec![TransformFn::Scale(2.0, 2.0)]
        );
        assert_eq!(
            xform("<div>x</div>", "div { transform: scale(2, 3) }", "div"),
            vec![TransformFn::Scale(2.0, 3.0)]
        );
        assert_eq!(
            xform("<div>x</div>", "div { transform: scaleX(2) }", "div"),
            vec![TransformFn::Scale(2.0, 1.0)]
        );
        assert_eq!(
            xform("<div>x</div>", "div { transform: scaleY(4) }", "div"),
            vec![TransformFn::Scale(1.0, 4.0)]
        );
    }

    #[test]
    fn transform_rotate_units() {
        let want = std::f32::consts::FRAC_PI_2;
        for css in [
            "div { transform: rotate(90deg) }",
            "div { transform: rotate(0.25turn) }",
            "div { transform: rotate(1.5708rad) }",
            "div { transform: rotate(100grad) }",
        ] {
            let f = xform("<div>x</div>", css, "div");
            match f.as_slice() {
                [TransformFn::Rotate(r)] => assert!((r - want).abs() < 1e-3, "{css}: {r}"),
                other => panic!("{css}: {other:?}"),
            }
        }
    }

    #[test]
    fn transform_skew() {
        let f = xform("<div>x</div>", "div { transform: skewX(10deg) }", "div");
        match f.as_slice() {
            [TransformFn::Skew(ax, ay)] => {
                assert!((ax - 10.0f32.to_radians()).abs() < 1e-4);
                assert_eq!(*ay, 0.0);
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn transform_matrix() {
        let f = xform(
            "<div>x</div>",
            "div { transform: matrix(1,0,0,1,30,40) }",
            "div",
        );
        assert_eq!(
            f,
            vec![TransformFn::Matrix([1.0, 0.0, 0.0, 1.0, 30.0, 40.0])]
        );
    }

    // E148-M1: a 3D function is kept as one, unless it stays in the plane.
    #[test]
    fn transform_functions_in_space() {
        let all = |v: &str| xform("<div>x</div>", &format!("div {{ transform: {v} }}"), "div");
        let one = |v: &str| match all(v).as_slice() {
            [f] => *f,
            o => panic!("{v}: {o:?}"),
        };
        let px = LengthPct::Px;
        let turn = std::f32::consts::FRAC_PI_2;
        for (v, want) in [
            ("rotateX(90deg)", SpaceFn::Rotate([1.0, 0.0, 0.0], turn)),
            ("rotateY(.25turn)", SpaceFn::Rotate([0.0, 1.0, 0.0], turn)),
            ("rotate3d(1, 2, 3, 90deg)", SpaceFn::Rotate([1.0, 2.0, 3.0], turn)),
            ("translate3d(1px, 2px, 5px)", SpaceFn::Translate(px(1.0), px(2.0), 5.0)),
            ("translateZ(5px)", SpaceFn::Translate(px(0.0), px(0.0), 5.0)),
            ("scale3d(2, 3, calc(2 * 2))", SpaceFn::Scale(2.0, 3.0, 4.0)),
            ("perspective(500px)", SpaceFn::Perspective(500.0)),
        ] {
            assert_eq!(one(v), TransformFn::Space(want), "{v}");
        }
        for (v, want) in [
            ("rotateZ(90deg)", TransformFn::Rotate(turn)),
            ("rotate3d(0, 0, 2, 90deg)", TransformFn::Rotate(turn)),
            ("translate3d(10px, 20px, 0)", TransformFn::Translate(px(10.0), px(20.0))),
            ("scale3d(2, 3, 1)", TransformFn::Scale(2.0, 3.0)),
            (
                "matrix3d(1,0,0,0, 0,1,0,0, 0,0,1,0, 7,8,0,1)",
                TransformFn::Matrix([1.0, 0.0, 0.0, 1.0, 7.0, 8.0]),
            ),
        ] {
            assert_eq!(one(v), want, "{v}");
        }
        // One bad function makes the declaration invalid.
        assert!(all("translateZ(5%) rotate(1deg)").is_empty());
    }

    // E148-M1: the properties around `transform`.
    #[test]
    fn perspective_and_third_values() {
        let (doc, t) = style(
            "<div>x</div>",
            "div { perspective: 500px; perspective-origin: left 10px; scale: 1 2 3;
                   transform-origin: right 10px 20px; translate: 1px 2px 3px;
                   rotate: x 90deg; transform-box: fill-box }",
        );
        let c = t.computed(find(&doc, "div"));
        assert_eq!(c.perspective(), Some(500.0));
        let v = |n| serialize::value(c, None, n).unwrap_or_default();
        assert_eq!(v("perspective-origin"), "0% 10px");
        assert_eq!(v("transform-origin"), "100% 10px 20px");
        assert_eq!([v("translate"), v("rotate"), v("scale")], ["1px 2px 3px", "x 90deg", "1 2 3"]);
        assert_eq!(v("transform-box"), "fill-box");
    }

    #[test]
    fn transform_multiple_in_order() {
        let f = xform(
            "<div>x</div>",
            "div { transform: translate(10px) rotate(45deg) }",
            "div",
        );
        assert_eq!(f.len(), 2);
        assert_eq!(
            f[0],
            TransformFn::Translate(LengthPct::Px(10.0), LengthPct::Px(0.0))
        );
        match f[1] {
            TransformFn::Rotate(r) => assert!((r - 45.0f32.to_radians()).abs() < 1e-4),
            ref o => panic!("{o:?}"),
        }
    }

    #[test]
    fn transform_none_and_bad_fn() {
        let (doc, t) = style("<div>x</div>", "div { transform: none }");
        assert!(t.computed(find(&doc, "div")).transform.is_empty());
        // unknown function → invalid → leaves initial (empty).
        let (doc2, t2) = style("<div>x</div>", "div { transform: foo(1) bar(2) }");
        assert!(t2.computed(find(&doc2, "div")).transform.is_empty());
    }

    // E45-M1: individual transform properties.
    #[test]
    fn individual_translate_prop() {
        let (doc, t) = style("<div>x</div>", "div { translate: 20px 10px }");
        assert_eq!(
            t.computed(find(&doc, "div")).individual_transform.as_deref().unwrap().translate,
            Some((LengthPct::Px(20.0), LengthPct::Px(10.0)))
        );
        // y defaults to 0.
        let (doc2, t2) = style("<div>x</div>", "div { translate: 5px }");
        assert_eq!(
            t2.computed(find(&doc2, "div")).individual_transform.as_deref().unwrap().translate,
            Some((LengthPct::Px(5.0), LengthPct::Px(0.0)))
        );
        // none → unset.
        let (doc3, t3) = style("<div>x</div>", "div { translate: none }");
        let it = t3.computed(find(&doc3, "div")).individual_transform.clone();
        assert!(it.is_none() || it.unwrap().translate.is_none());
    }

    #[test]
    fn individual_rotate_prop() {
        let (doc, t) = style("<div>x</div>", "div { rotate: 45deg }");
        match t.computed(find(&doc, "div")).individual_transform.as_deref().unwrap().rotate {
            Some(r) => assert!((r - 45.0f32.to_radians()).abs() < 1e-3, "{r}"),
            None => panic!("expected rotate"),
        }
        // axis z form keeps the angle.
        let (doc2, t2) = style("<div>x</div>", "div { rotate: z 90deg }");
        match t2.computed(find(&doc2, "div")).individual_transform.as_deref().unwrap().rotate {
            Some(r) => assert!((r - std::f32::consts::FRAC_PI_2).abs() < 1e-3, "{r}"),
            None => panic!("expected rotate"),
        }
        // E148-M1: another axis is kept.
        let (doc3, t3) = style("<div>x</div>", "div { rotate: 90deg 0 1 0 }");
        let own = t3.computed(find(&doc3, "div")).individual_transform.as_deref().unwrap();
        let turn = std::f32::consts::FRAC_PI_2;
        assert_eq!((own.rotate, own.rotate_axis), (Some(turn), Some([0.0, 1.0, 0.0])));
    }

    #[test]
    fn individual_scale_prop() {
        let (doc, t) = style("<div>x</div>", "div { scale: 2 }");
        assert_eq!(
            t.computed(find(&doc, "div")).individual_transform.as_deref().unwrap().scale,
            Some((2.0, 2.0))
        );
        let (doc2, t2) = style("<div>x</div>", "div { scale: 2 3 }");
        assert_eq!(
            t2.computed(find(&doc2, "div")).individual_transform.as_deref().unwrap().scale,
            Some((2.0, 3.0))
        );
        // percentage form.
        let (doc3, t3) = style("<div>x</div>", "div { scale: 50% }");
        assert_eq!(
            t3.computed(find(&doc3, "div")).individual_transform.as_deref().unwrap().scale,
            Some((0.5, 0.5))
        );
    }

    #[test]
    fn individual_transform_props_default_none() {
        let (doc, t) = style("<div>x</div>", "div { color: red }");
        assert!(t.computed(find(&doc, "div")).individual_transform.is_none());
    }

    // E69-M1: CSS Motion Path — offset-path / offset-distance.
    #[test]
    fn offset_path_parse() {
        let (doc, t) = style(
            "<div>x</div>",
            "div { offset-path: path('M0,0 L200,100'); offset-distance: 50% }",
        );
        let o = t.computed(find(&doc, "div")).offset.clone().unwrap();
        assert_eq!(o.path, OffsetPathValue::Path("M0,0 L200,100".to_string()));
        assert_eq!(o.distance, LengthPct::Percent(50.0));
    }

    #[test]
    fn offset_path_none_and_default() {
        // `none` keyword → None value.
        let (doc, t) = style("<div>x</div>", "div { offset-path: none }");
        let o = t.computed(find(&doc, "div")).offset.clone();
        assert!(o.is_none() || o.unwrap().path == OffsetPathValue::None);
        // No offset-* at all → byte-identical (offset stays None).
        let (doc2, t2) = style("<div>x</div>", "div { color: red }");
        assert!(t2.computed(find(&doc2, "div")).offset.is_none());
        // offset-distance default is 0px when only path is set.
        let (doc3, t3) = style("<div>x</div>", "div { offset-path: path('M0,0 L10,0') }");
        assert_eq!(
            t3.computed(find(&doc3, "div")).offset.clone().unwrap().distance,
            LengthPct::Px(0.0)
        );
    }

    // E69-M2: offset-rotate parse mapping.
    #[test]
    fn offset_rotate_parse() {
        use std::f32::consts::PI;
        let rot = |css: &str| {
            let (doc, t) = style(
                "<div>x</div>",
                &format!("div {{ offset-path: path('M0,0 L10,0'); offset-rotate: {css} }}"),
            );
            t.computed(find(&doc, "div")).offset.clone().unwrap().rotate
        };
        // Default (offset-path only) → auto with 0 extra.
        let (d0, t0) = style("<div>x</div>", "div { offset-path: path('M0,0 L10,0') }");
        assert_eq!(
            t0.computed(find(&d0, "div")).offset.clone().unwrap().rotate,
            OffsetRotate::Auto(0.0)
        );
        assert_eq!(rot("auto"), OffsetRotate::Auto(0.0));
        match rot("reverse") {
            OffsetRotate::Auto(a) => assert!((a - PI).abs() < 1e-4, "reverse ≈ π, got {a}"),
            r => panic!("reverse should be Auto(π), got {r:?}"),
        }
        match rot("45deg") {
            OffsetRotate::Fixed(a) => assert!((a - PI / 4.0).abs() < 1e-4, "45deg ≈ π/4, got {a}"),
            r => panic!("45deg should be Fixed(π/4), got {r:?}"),
        }
        match rot("auto 90deg") {
            OffsetRotate::Auto(a) => assert!((a - PI / 2.0).abs() < 1e-4, "auto 90deg ≈ π/2, got {a}"),
            r => panic!("auto 90deg should be Auto(π/2), got {r:?}"),
        }
    }

    // E69-M3: offset-path: ray() / basic shapes; offset-anchor; offset shorthand.
    #[test]
    fn offset_path_ray_and_shape_parse() {
        use std::f32::consts::PI;
        let path = |css: &str| {
            let (doc, t) = style("<div>x</div>", &format!("div {{ offset-path: {css} }}"));
            t.computed(find(&doc, "div")).offset.clone().unwrap().path
        };
        match path("ray(45deg)") {
            OffsetPathValue::Ray { angle } => {
                assert!((angle - PI / 4.0).abs() < 1e-4, "ray(45deg) ≈ π/4, got {angle}")
            }
            v => panic!("ray(45deg) should be Ray, got {v:?}"),
        }
        assert!(
            matches!(path("circle(50%)"), OffsetPathValue::Shape(ClipShape::Circle { .. })),
            "circle(50%) → Shape(Circle)"
        );
        assert!(
            matches!(
                path("polygon(0 0, 10px 0, 10px 10px)"),
                OffsetPathValue::Shape(ClipShape::Polygon(_))
            ),
            "polygon(...) → Shape(Polygon)"
        );
    }

    #[test]
    fn offset_anchor_parse() {
        let anchor = |css: &str| {
            let (doc, t) = style(
                "<div>x</div>",
                &format!("div {{ offset-path: path('M0,0 L10,0'); offset-anchor: {css} }}"),
            );
            t.computed(find(&doc, "div")).offset.clone().unwrap().anchor
        };
        assert_eq!(anchor("auto"), OffsetAnchor::Auto);
        assert_eq!(
            anchor("left top"),
            OffsetAnchor::Position(LengthPct::Percent(0.0), LengthPct::Percent(0.0))
        );
        assert_eq!(
            anchor("10px 20px"),
            OffsetAnchor::Position(LengthPct::Px(10.0), LengthPct::Px(20.0))
        );
    }

    #[test]
    fn offset_shorthand_parse() {
        use std::f32::consts::PI;
        let (doc, t) = style(
            "<div>x</div>",
            "div { offset: path('M0,0 L10,0') 50% auto / center }",
        );
        let o = t.computed(find(&doc, "div")).offset.clone().unwrap();
        assert_eq!(o.path, OffsetPathValue::Path("M0,0 L10,0".to_string()));
        assert_eq!(o.distance, LengthPct::Percent(50.0));
        assert_eq!(o.rotate, OffsetRotate::Auto(0.0));
        assert_eq!(
            o.anchor,
            OffsetAnchor::Position(LengthPct::Percent(50.0), LengthPct::Percent(50.0))
        );
        // A ray + fixed angle, no slash → anchor stays Auto.
        let (d2, t2) = style("<div>x</div>", "div { offset: ray(90deg) 30px 45deg }");
        let o2 = t2.computed(find(&d2, "div")).offset.clone().unwrap();
        assert!(matches!(o2.path, OffsetPathValue::Ray { .. }));
        assert_eq!(o2.distance, LengthPct::Px(30.0));
        match o2.rotate {
            OffsetRotate::Fixed(a) => assert!((a - PI / 4.0).abs() < 1e-4),
            r => panic!("45deg → Fixed(π/4), got {r:?}"),
        }
        assert_eq!(o2.anchor, OffsetAnchor::Auto);
    }

    // E45-M3: 3D presentation properties (perspective / backface-visibility /
    // transform-style). Only the two flags are stored; perspective is parsed and
    // ignored (accepted without error).
    #[test]
    fn backface_visibility_prop() {
        let (doc, t) = style("<div>x</div>", "div { backface-visibility: hidden }");
        assert!(t.computed(find(&doc, "div")).backface_visibility_hidden);
        let (doc2, t2) = style("<div>x</div>", "div { backface-visibility: visible }");
        assert!(!t2.computed(find(&doc2, "div")).backface_visibility_hidden);
        // default is visible (false).
        let (doc3, t3) = style("<div>x</div>", "div { color: red }");
        assert!(!t3.computed(find(&doc3, "div")).backface_visibility_hidden);
    }

    #[test]
    fn transform_style_prop() {
        let (doc, t) = style("<div>x</div>", "div { transform-style: preserve-3d }");
        assert!(t.computed(find(&doc, "div")).transform_style_preserve3d);
        let (doc2, t2) = style("<div>x</div>", "div { transform-style: flat }");
        assert!(!t2.computed(find(&doc2, "div")).transform_style_preserve3d);
        // default is flat (false).
        let (doc3, t3) = style("<div>x</div>", "div { color: red }");
        assert!(!t3.computed(find(&doc3, "div")).transform_style_preserve3d);
    }

    #[test]
    fn perspective_parses_without_error() {
        // perspective / perspective-origin are accepted (parse-and-ignore): the
        // rest of the rule still applies, so `color: red` takes effect.
        let (doc, t) = style(
            "<div>x</div>",
            "div { perspective: 500px; perspective-origin: top left; color: red }",
        );
        assert_eq!(t.computed(find(&doc, "div")).color, red());
    }

    #[test]
    fn transform_origin_forms() {
        let (doc, t) = style("<div>x</div>", "div { transform-origin: top left }");
        assert_eq!(
            t.computed(find(&doc, "div")).transform_origin,
            (LengthPct::Percent(0.0), LengthPct::Percent(0.0))
        );
        let (doc2, t2) = style("<div>x</div>", "div { transform-origin: center }");
        assert_eq!(
            t2.computed(find(&doc2, "div")).transform_origin,
            (LengthPct::Percent(50.0), LengthPct::Percent(50.0))
        );
        let (doc3, t3) = style("<div>x</div>", "div { transform-origin: 10px 20px }");
        assert_eq!(
            t3.computed(find(&doc3, "div")).transform_origin,
            (LengthPct::Px(10.0), LengthPct::Px(20.0))
        );
        // default initial = center.
        let (doc4, t4) = style("<div>x</div>", "div { color: red }");
        assert_eq!(
            t4.computed(find(&doc4, "div")).transform_origin,
            (LengthPct::Percent(50.0), LengthPct::Percent(50.0))
        );
        // E49-M3: axis-aware — `bottom right` now resolves x=right, y=bottom.
        let (doc5, t5) = style("<div>x</div>", "div { transform-origin: bottom right }");
        assert_eq!(
            t5.computed(find(&doc5, "div")).transform_origin,
            (LengthPct::Percent(100.0), LengthPct::Percent(100.0))
        );
    }

    // --- E15-M1: object-fit / object-position / image-rendering ---

    #[test]
    fn object_fit_keywords() {
        use computed::ObjectFit;
        for (kw, want) in [
            ("fill", ObjectFit::Fill),
            ("contain", ObjectFit::Contain),
            ("cover", ObjectFit::Cover),
            ("none", ObjectFit::None),
            ("scale-down", ObjectFit::ScaleDown),
        ] {
            let css = format!("img {{ object-fit: {kw} }}");
            let (doc, t) = style("<img>", &css);
            assert_eq!(t.computed(find(&doc, "img")).object_fit, want, "{kw}");
        }
        // default initial = Fill; unknown keyword ignored → stays Fill.
        let (doc, t) = style("<img>", "img { object-fit: bogus }");
        assert_eq!(t.computed(find(&doc, "img")).object_fit, ObjectFit::Fill);
    }

    #[test]
    fn image_rendering_keywords() {
        use computed::ImageRendering;
        for (kw, want) in [
            ("auto", ImageRendering::Auto),
            ("smooth", ImageRendering::Smooth),
            ("high-quality", ImageRendering::HighQuality),
            ("pixelated", ImageRendering::Pixelated),
            ("crisp-edges", ImageRendering::CrispEdges),
        ] {
            let css = format!("img {{ image-rendering: {kw} }}");
            let (doc, t) = style("<img>", &css);
            assert_eq!(t.computed(find(&doc, "img")).image_rendering, want, "{kw}");
        }
    }

    #[test]
    fn object_position_one_and_two_values() {
        // 1 value → y defaults to center (50%).
        let (doc, t) = style("<img>", "img { object-position: 10px }");
        assert_eq!(
            t.computed(find(&doc, "img")).object_position,
            (LengthPct::Px(10.0), LengthPct::Percent(50.0))
        );
        // 2 values.
        let (doc2, t2) = style("<img>", "img { object-position: left top }");
        assert_eq!(
            t2.computed(find(&doc2, "img")).object_position,
            (LengthPct::Percent(0.0), LengthPct::Percent(0.0))
        );
        // default initial = center center.
        let (doc3, t3) = style("<img>", "img { color: red }");
        assert_eq!(
            t3.computed(find(&doc3, "img")).object_position,
            (LengthPct::Percent(50.0), LengthPct::Percent(50.0))
        );
    }

    #[test]
    fn image_rendering_inherits_object_fit_does_not() {
        use computed::{ImageRendering, ObjectFit};
        let (doc, t) = style(
            "<div><img></div>",
            "div { image-rendering: pixelated; object-fit: cover }",
        );
        let img = t.computed(find(&doc, "img"));
        // image-rendering is inherited from the div.
        assert_eq!(img.image_rendering, ImageRendering::Pixelated);
        // object-fit is NOT inherited → resets to the initial Fill on the child.
        assert_eq!(img.object_fit, ObjectFit::Fill);
    }

    // --- E6-M3: direction / unicode-bidi / spacing / transform / white-space ---

    #[test]
    fn direction_rtl_and_inherits() {
        let (doc, t) = style("<div><p>x</p></div>", "div { direction: rtl }");
        assert_eq!(t.computed(find(&doc, "div")).direction, Direction::Rtl);
        // child inherits.
        assert_eq!(t.computed(find(&doc, "p")).direction, Direction::Rtl);
    }

    #[test]
    fn unicode_bidi_not_inherited() {
        let (doc, t) = style("<div><p>x</p></div>", "div { unicode-bidi: bidi-override }");
        assert_eq!(
            t.computed(find(&doc, "div")).unicode_bidi,
            UnicodeBidi::BidiOverride
        );
        // NOT inherited → child stays Normal.
        assert_eq!(
            t.computed(find(&doc, "p")).unicode_bidi,
            UnicodeBidi::Normal
        );
    }

    // --- E64-M1: HTML `dir` attribute → CSS `direction` via UA stylesheet ---

    /// E108-M7: whatever the order of the declarations.
    #[test]
    fn logical_sides_follow_the_direction() {
        let (doc, t) = style("<ul dir=rtl><li>x</ul><p>y", "p { padding-inline-start: 3px; direction: rtl }");
        let ul = t.computed(find(&doc, "ul"));
        assert_eq!((&ul.padding_left, &ul.padding_right), (&Length::Px(0.0), &Length::Px(40.0)));
        assert_eq!(t.computed(find(&doc, "p")).padding_right, Length::Px(3.0));
    }

    #[test]
    fn dir_attr_rtl_sets_direction() {
        let (doc, t) = style("<p dir=rtl>x</p>", "");
        assert_eq!(t.computed(find(&doc, "p")).direction, Direction::Rtl);
    }

    #[test]
    fn dir_attr_ltr_sets_direction() {
        let (doc, t) = style("<p dir=ltr>x</p>", "");
        assert_eq!(t.computed(find(&doc, "p")).direction, Direction::Ltr);
    }

    #[test]
    fn dir_attr_inherits_to_child() {
        let (doc, t) = style("<div dir=rtl><span>x</span></div>", "");
        assert_eq!(t.computed(find(&doc, "div")).direction, Direction::Rtl);
        // `direction` is inherited → the span without its own dir picks it up.
        assert_eq!(t.computed(find(&doc, "span")).direction, Direction::Rtl);
    }

    #[test]
    fn bdo_dir_rtl_forces_bidi_override() {
        let (doc, t) = style("<bdo dir=rtl>x</bdo>", "");
        let s = t.computed(find(&doc, "bdo"));
        assert_eq!(s.direction, Direction::Rtl);
        assert_eq!(s.unicode_bidi, UnicodeBidi::IsolateOverride);
    }

    #[test]
    fn bdi_defaults_to_unicode_bidi_isolate() {
        // E64-M2: `<bdi>` gets `unicode-bidi: isolate` from the UA stylesheet.
        let (doc, t) = style("<bdi>x</bdi>", "");
        assert_eq!(
            t.computed(find(&doc, "bdi")).unicode_bidi,
            UnicodeBidi::Isolate
        );
    }

    #[test]
    fn no_dir_attr_keeps_initial_direction() {
        let (doc, t) = style("<p>x</p>", "");
        assert_eq!(t.computed(find(&doc, "p")).direction, Direction::Ltr);
    }

    // --- E64-M3: `dir=auto` first-strong-character heuristic ---

    #[test]
    fn dir_auto_leading_strong_rtl() {
        let (doc, t) = style("<p dir=auto>\u{05E9}\u{05DC}\u{05D5}\u{05DD} world</p>", "");
        assert_eq!(t.computed(find(&doc, "p")).direction, Direction::Rtl);
    }

    #[test]
    fn dir_auto_leading_strong_ltr() {
        let (doc, t) = style("<p dir=auto>hello \u{05E2}\u{05D5}\u{05DC}\u{05DD}</p>", "");
        assert_eq!(t.computed(find(&doc, "p")).direction, Direction::Ltr);
    }

    #[test]
    fn dir_auto_no_strong_char_defaults_ltr() {
        let (doc, t) = style("<p dir=auto>123 456</p>", "");
        assert_eq!(t.computed(find(&doc, "p")).direction, Direction::Ltr);
    }

    #[test]
    fn bdi_no_dir_auto_resolves_rtl() {
        let (doc, t) = style("<bdi>\u{05E9}\u{05DC}\u{05D5}\u{05DD}</bdi>", "");
        assert_eq!(t.computed(find(&doc, "bdi")).direction, Direction::Rtl);
    }

    #[test]
    fn bdi_explicit_dir_ltr_wins_over_auto() {
        let (doc, t) = style("<bdi dir=ltr>\u{05E9}\u{05DC}\u{05D5}\u{05DD}</bdi>", "");
        assert_eq!(t.computed(find(&doc, "bdi")).direction, Direction::Ltr);
    }

    #[test]
    fn dir_auto_child_inherits_resolved_direction() {
        let (doc, t) = style("<div dir=auto>\u{05E9}\u{05DC}\u{05D5}\u{05DD}<span>x</span></div>", "");
        assert_eq!(t.computed(find(&doc, "div")).direction, Direction::Rtl);
        // child without its own dir inherits the auto-resolved direction.
        assert_eq!(t.computed(find(&doc, "span")).direction, Direction::Rtl);
    }

    // --- E18-M3: writing-mode / text-orientation ---

    #[test]
    fn writing_mode_values_and_inherit() {
        for (kw, want) in [
            ("horizontal-tb", WritingMode::HorizontalTb),
            ("vertical-rl", WritingMode::VerticalRl),
            ("vertical-lr", WritingMode::VerticalLr),
            ("sideways-rl", WritingMode::SidewaysRl),
            ("sideways-lr", WritingMode::SidewaysLr),
        ] {
            let (doc, t) = style("<p>x</p>", &format!("p {{ writing-mode: {kw} }}"));
            assert_eq!(t.computed(find(&doc, "p")).writing_mode, want);
        }
        // inherited: a child inherits the parent's writing-mode.
        let (doc, t) = style("<div><p>x</p></div>", "div { writing-mode: vertical-rl }");
        assert_eq!(
            t.computed(find(&doc, "div")).writing_mode,
            WritingMode::VerticalRl
        );
        assert_eq!(
            t.computed(find(&doc, "p")).writing_mode,
            WritingMode::VerticalRl
        );
    }

    #[test]
    fn an_inline_with_other_lines_is_a_block() {
        let (doc, t) = style("<p><b>x</b><i>y</i></p>", "b { writing-mode: vertical-rl } i { writing-mode: horizontal-tb }");
        assert_eq!(t.computed(find(&doc, "b")).display, Display::InlineBlock);
        assert_eq!(t.computed(find(&doc, "i")).display, Display::Inline);
    }

    #[test]
    fn text_orientation_values_and_inherit() {
        for (kw, want) in [
            ("mixed", TextOrientation::Mixed),
            ("upright", TextOrientation::Upright),
            ("sideways", TextOrientation::Sideways),
        ] {
            let (doc, t) = style("<p>x</p>", &format!("p {{ text-orientation: {kw} }}"));
            assert_eq!(t.computed(find(&doc, "p")).text_orientation, want);
        }
        // inherited.
        let (doc, t) = style(
            "<div><span>x</span></div>",
            "div { text-orientation: upright }",
        );
        assert_eq!(
            t.computed(find(&doc, "span")).text_orientation,
            TextOrientation::Upright
        );
    }

    #[test]
    fn writing_mode_initial_is_horizontal() {
        // Default page: writing-mode initial is HorizontalTb (byte-identity gate).
        let (doc, t) = style("<p>x</p>", "");
        let p = t.computed(find(&doc, "p"));
        assert_eq!(p.writing_mode, WritingMode::HorizontalTb);
        assert!(!p.writing_mode.is_vertical());
        assert_eq!(p.text_orientation, TextOrientation::Mixed);
    }

    #[test]
    fn letter_word_spacing_lengths() {
        let (doc, t) = style("<p>x</p>", "p { letter-spacing: 5px; word-spacing: 3px }");
        let p = t.computed(find(&doc, "p"));
        assert_eq!(p.letter_spacing, 5.0);
        assert_eq!(p.word_spacing, 3.0);
        // normal → 0.
        let (doc2, t2) = style("<p>x</p>", "p { letter-spacing: normal }");
        assert_eq!(t2.computed(find(&doc2, "p")).letter_spacing, 0.0);
        // 2em against 16px font = 32.
        let (doc3, t3) = style("<p>x</p>", "p { font-size: 16px; letter-spacing: 2em }");
        assert_eq!(t3.computed(find(&doc3, "p")).letter_spacing, 32.0);
    }

    #[test]
    fn spacing_inherits() {
        let (doc, t) = style(
            "<div><span>x</span></div>",
            "div { letter-spacing: 4px; word-spacing: 6px }",
        );
        let s = t.computed(find(&doc, "span"));
        assert_eq!(s.letter_spacing, 4.0);
        assert_eq!(s.word_spacing, 6.0);
    }

    // E46-M1
    #[test]
    fn font_feature_settings_parses_pairs() {
        let (doc, t) = style(
            "<p>x</p>",
            r#"p { font-feature-settings: "liga" 0, "smcp" 1 }"#,
        );
        let p = t.computed(find(&doc, "p"));
        assert_eq!(p.font_features(), &[(*b"liga", 0), (*b"smcp", 1)]);
    }

    // E46-M1: bare tag = on (1); `on`/`off` keywords map to 1/0; short tags pad.
    #[test]
    fn font_feature_settings_value_forms() {
        let (doc, t) = style(
            "<p>x</p>",
            r#"p { font-feature-settings: "kern", "liga" off, "aa" on }"#,
        );
        let p = t.computed(find(&doc, "p"));
        assert_eq!(
            p.font_features(),
            &[(*b"kern", 1), (*b"liga", 0), (*b"aa  ", 1)]
        );
    }

    // E46-M1: `normal` (and the default) → no features.
    #[test]
    fn font_feature_settings_normal_is_empty() {
        let (doc, t) = style("<p>x</p>", "p { font-feature-settings: normal }");
        assert!(t.computed(find(&doc, "p")).font_features().is_empty());
        let (doc2, t2) = style("<p>x</p>", "");
        assert!(t2.computed(find(&doc2, "p")).font_features().is_empty());
        assert!(t2.computed(find(&doc2, "p")).font_feature_settings.is_none());
    }

    // E46-M1
    #[test]
    fn font_kerning_keywords() {
        let (doc, t) = style("<p>x</p>", "p { font-kerning: none }");
        assert_eq!(t.computed(find(&doc, "p")).font_kerning, FontKerning::None);
        let (doc2, t2) = style("<p>x</p>", "p { font-kerning: normal }");
        assert_eq!(t2.computed(find(&doc2, "p")).font_kerning, FontKerning::Normal);
        // default = auto.
        let (doc3, t3) = style("<p>x</p>", "");
        assert_eq!(t3.computed(find(&doc3, "p")).font_kerning, FontKerning::Auto);
    }

    // E46-M1: font-* are inherited.
    #[test]
    fn font_feature_settings_and_kerning_inherit() {
        let (doc, t) = style(
            "<div><span>x</span></div>",
            r#"div { font-feature-settings: "smcp" 1; font-kerning: none }"#,
        );
        let s = t.computed(find(&doc, "span"));
        assert_eq!(s.font_features(), &[(*b"smcp", 1)]);
        assert_eq!(s.font_kerning, FontKerning::None);
    }

    // E46-M2: font-variant-* longhands parse to the right enums.
    #[test]
    fn font_variant_longhands_parse() {
        let (doc, t) = style("<p>x</p>", "p { font-variant-caps: small-caps }");
        assert_eq!(
            t.computed(find(&doc, "p")).font_variant_caps,
            FontVariantCaps::SmallCaps
        );
        let (doc, t) = style("<p>x</p>", "p { font-variant-numeric: tabular-nums }");
        assert_eq!(
            t.computed(find(&doc, "p")).font_variant_numeric,
            FontVariantNumeric::Tabular
        );
        let (doc, t) = style(
            "<p>x</p>",
            "p { font-variant-ligatures: no-common-ligatures }",
        );
        assert_eq!(
            t.computed(find(&doc, "p")).font_variant_ligatures,
            FontVariantLigatures::NoCommon
        );
    }

    // E46-M2: variant longhands map to OpenType features in effective_font_features.
    #[test]
    fn font_variant_effective_features() {
        let (doc, t) = style("<p>x</p>", "p { font-variant-numeric: tabular-nums }");
        assert!(t
            .computed(find(&doc, "p"))
            .effective_font_features()
            .contains(&(*b"tnum", 1)));
        let (doc, t) = style(
            "<p>x</p>",
            "p { font-variant-ligatures: no-common-ligatures }",
        );
        assert!(t
            .computed(find(&doc, "p"))
            .effective_font_features()
            .contains(&(*b"liga", 0)));
        // small-caps → smcp 1.
        let (doc, t) = style("<p>x</p>", "p { font-variant-caps: small-caps }");
        assert!(t
            .computed(find(&doc, "p"))
            .effective_font_features()
            .contains(&(*b"smcp", 1)));
    }

    // E46-M2: font-feature-settings wins over font-variant on a tag conflict, and
    // it must be the LAST occurrence so rustybuzz applies it last (last-wins).
    #[test]
    fn font_variant_feature_settings_merge_order() {
        let (doc, t) = style(
            "<p>x</p>",
            r#"p { font-variant-ligatures: no-common-ligatures;
                   font-feature-settings: "liga" 1 }"#,
        );
        let eff = t.computed(find(&doc, "p")).effective_font_features();
        // variant liga 0 first, feature-settings liga 1 last → authoritative.
        let liga_positions: Vec<usize> = eff
            .iter()
            .enumerate()
            .filter(|(_, (tag, _))| tag == b"liga")
            .map(|(i, _)| i)
            .collect();
        assert_eq!(eff[*liga_positions.last().unwrap()], (*b"liga", 1));
        assert!(eff.iter().any(|p| *p == (*b"liga", 0)));
        // feature-settings entry comes after the variant entry.
        assert!(liga_positions.last().unwrap() > liga_positions.first().unwrap());
    }

    // E46-M2: default (all Normal, no settings) → effective == empty == the
    // borrowed font_features slice (byte-identical shaping input).
    #[test]
    fn font_variant_default_effective_empty() {
        let (doc, t) = style("<p>x</p>", "");
        let p = t.computed(find(&doc, "p"));
        assert!(p.effective_font_features().is_empty());
        assert_eq!(p.effective_font_features().as_slice(), p.font_features());
    }

    // E46-M2: `font-variant` shorthand (MVP). small-caps sets caps; normal resets.
    #[test]
    fn font_variant_shorthand() {
        let (doc, t) = style("<p>x</p>", "p { font-variant: small-caps }");
        assert_eq!(
            t.computed(find(&doc, "p")).font_variant_caps,
            FontVariantCaps::SmallCaps
        );
        let (doc, t) = style(
            "<div><p>x</p></div>",
            "div { font-variant: small-caps } p { font-variant: normal }",
        );
        assert_eq!(
            t.computed(find(&doc, "p")).font_variant_caps,
            FontVariantCaps::Normal
        );
    }

    // E46-M2: font-variant-* are inherited.
    #[test]
    fn font_variant_inherits() {
        let (doc, t) = style(
            "<div><span>x</span></div>",
            "div { font-variant-caps: small-caps; font-variant-numeric: tabular-nums }",
        );
        let s = t.computed(find(&doc, "span"));
        assert_eq!(s.font_variant_caps, FontVariantCaps::SmallCaps);
        assert_eq!(s.font_variant_numeric, FontVariantNumeric::Tabular);
    }

    // E46-M3: font-variation-settings parses to (axis, coord) pairs; negative
    // coords are kept (e.g. `slnt` -10).
    #[test]
    fn font_variation_settings_parses_pairs() {
        let (doc, t) = style(
            "<p>x</p>",
            r#"p { font-variation-settings: "wght" 700, "slnt" -10 }"#,
        );
        let p = t.computed(find(&doc, "p"));
        assert_eq!(p.font_variations(), &[(*b"wght", 700.0), (*b"slnt", -10.0)]);
    }

    // E46-M3: `normal` (and the default) → no variation axes.
    #[test]
    fn font_variation_settings_normal_is_empty() {
        let (doc, t) = style("<p>x</p>", "p { font-variation-settings: normal }");
        let p = t.computed(find(&doc, "p"));
        assert!(p.font_variations().is_empty());
        assert!(p.font_variation_settings.is_none());
        let (doc2, t2) = style("<p>x</p>", "");
        assert!(t2.computed(find(&doc2, "p")).font_variation_settings.is_none());
    }

    // E46-M3: font-variation-settings is inherited.
    #[test]
    fn font_variation_settings_inherits() {
        let (doc, t) = style(
            "<div><span>x</span></div>",
            r#"div { font-variation-settings: "wght" 600 }"#,
        );
        let s = t.computed(find(&doc, "span"));
        assert_eq!(s.font_variations(), &[(*b"wght", 600.0)]);
    }

    #[test]
    fn text_indent_lengths_and_inherit() {
        // px / % / em against the element's own font-size.
        let (doc, t) = style("<p>x</p>", "p { text-indent: 20px }");
        assert_eq!(t.computed(find(&doc, "p")).text_indent, LengthPct::Px(20.0));
        let (doc, t) = style("<p>x</p>", "p { text-indent: 25% }");
        assert_eq!(
            t.computed(find(&doc, "p")).text_indent,
            LengthPct::Percent(25.0)
        );
        let (doc, t) = style("<p>x</p>", "p { font-size: 16px; text-indent: 2em }");
        assert_eq!(t.computed(find(&doc, "p")).text_indent, LengthPct::Px(32.0));
        // initial = 0.
        let (doc, t) = style("<p>x</p>", "");
        assert_eq!(t.computed(find(&doc, "p")).text_indent, LengthPct::Px(0.0));
        // inherited to descendant.
        let (doc, t) = style("<div><span>x</span></div>", "div { text-indent: 12px }");
        assert_eq!(
            t.computed(find(&doc, "span")).text_indent,
            LengthPct::Px(12.0)
        );
    }

    #[test]
    fn text_justify_values_and_inherit() {
        for (kw, want) in [
            ("auto", TextJustify::Auto),
            ("inter-word", TextJustify::InterWord),
            ("none", TextJustify::None),
        ] {
            let (doc, t) = style("<p>x</p>", &format!("p {{ text-justify: {kw} }}"));
            assert_eq!(t.computed(find(&doc, "p")).text_justify, want);
        }
        // initial = Auto.
        let (doc, t) = style("<p>x</p>", "");
        assert_eq!(t.computed(find(&doc, "p")).text_justify, TextJustify::Auto);
        // inherited to descendant.
        let (doc, t) = style(
            "<div><span>x</span></div>",
            "div { text-justify: inter-word }",
        );
        assert_eq!(
            t.computed(find(&doc, "span")).text_justify,
            TextJustify::InterWord
        );
    }

    #[test]
    fn text_transform_values_and_inherit() {
        for (kw, want) in [
            ("uppercase", TextTransform::Uppercase),
            ("lowercase", TextTransform::Lowercase),
            ("capitalize", TextTransform::Capitalize),
            ("none", TextTransform::None),
        ] {
            let (doc, t) = style("<p>x</p>", &format!("p {{ text-transform: {kw} }}"));
            assert_eq!(t.computed(find(&doc, "p")).text_transform, want);
        }
        // inherited.
        let (doc, t) = style(
            "<div><span>x</span></div>",
            "div { text-transform: uppercase }",
        );
        assert_eq!(
            t.computed(find(&doc, "span")).text_transform,
            TextTransform::Uppercase
        );
    }

    #[test]
    fn white_space_values_and_inherit() {
        for (kw, want) in [
            ("normal", WhiteSpace::Normal),
            ("pre", WhiteSpace::Pre),
            ("nowrap", WhiteSpace::Nowrap),
            ("pre-wrap", WhiteSpace::PreWrap),
            ("pre-line", WhiteSpace::PreLine),
        ] {
            let (doc, t) = style("<p>x</p>", &format!("p {{ white-space: {kw} }}"));
            assert_eq!(t.computed(find(&doc, "p")).white_space, want);
        }
        // break-spaces (E22-M1).
        let (doc, t) = style("<p>x</p>", "p { white-space: break-spaces }");
        assert_eq!(
            t.computed(find(&doc, "p")).white_space,
            WhiteSpace::BreakSpaces
        );
        // inherited.
        let (doc, t) = style("<div><span>x</span></div>", "div { white-space: pre }");
        assert_eq!(t.computed(find(&doc, "span")).white_space, WhiteSpace::Pre);
    }

    #[test]
    fn text_wrap_mode_and_style_longhands() {
        // text-wrap-mode longhand.
        let (doc, t) = style("<p>x</p>", "p { text-wrap-mode: nowrap }");
        assert_eq!(t.computed(find(&doc, "p")).text_wrap, TextWrap::Nowrap);
        let (doc, t) = style("<p>x</p>", "p { text-wrap-mode: wrap }");
        assert_eq!(t.computed(find(&doc, "p")).text_wrap, TextWrap::Wrap);
        // text-wrap-style longhand.
        for (kw, want) in [
            ("balance", TextWrap::Balance),
            ("pretty", TextWrap::Pretty),
            ("stable", TextWrap::Wrap),
            ("auto", TextWrap::Wrap),
        ] {
            let (doc, t) = style("<p>x</p>", &format!("p {{ text-wrap-style: {kw} }}"));
            assert_eq!(t.computed(find(&doc, "p")).text_wrap, want);
        }
        // Shorthand single keyword unchanged.
        let (doc, t) = style("<p>x</p>", "p { text-wrap: balance }");
        assert_eq!(t.computed(find(&doc, "p")).text_wrap, TextWrap::Balance);
        let (doc, t) = style("<p>x</p>", "p { text-wrap: nowrap }");
        assert_eq!(t.computed(find(&doc, "p")).text_wrap, TextWrap::Nowrap);
        // Shorthand two values; nowrap mode wins.
        let (doc, t) = style("<p>x</p>", "p { text-wrap: wrap balance }");
        assert_eq!(t.computed(find(&doc, "p")).text_wrap, TextWrap::Balance);
        let (doc, t) = style("<p>x</p>", "p { text-wrap: nowrap pretty }");
        assert_eq!(t.computed(find(&doc, "p")).text_wrap, TextWrap::Nowrap);
    }

    #[test]
    fn word_break_values_and_inherit() {
        for (kw, want) in [
            ("normal", WordBreak::Normal),
            ("break-all", WordBreak::BreakAll),
            ("keep-all", WordBreak::KeepAll),
            ("break-word", WordBreak::BreakWord),
        ] {
            let (doc, t) = style("<p>x</p>", &format!("p {{ word-break: {kw} }}"));
            assert_eq!(t.computed(find(&doc, "p")).word_break, want);
        }
        let (doc, t) = style("<div><span>x</span></div>", "div { word-break: break-all }");
        assert_eq!(
            t.computed(find(&doc, "span")).word_break,
            WordBreak::BreakAll
        );
    }

    #[test]
    fn legacy_property_names() {
        let css = "p { grid-gap: 3px 5px; -WebKit-Transform: scale(2); -webkit-transition: -webkit-transform 1s;
            -webkit-text-size-adjust: none; --Webkit: 1 }";
        let (doc, t) = style("<p>x</p>", css);
        let s = t.computed(find(&doc, "p"));
        assert_eq!((&s.row_gap, &s.column_gap), (&Length::Px(3.0), &Length::Px(5.0)));
        assert_eq!(s.transform.len(), 1);
        assert_eq!(s.transitions[0].property, TransitionProp::Name("transform".into()));
        let (doc, t) = style("<p>x</p>", "p { -webkit-flex-direction: column; -webkit-order: 3 }");
        let s = t.computed(find(&doc, "p"));
        assert_eq!((s.flex_direction, s.order), (FlexDirection::Column, 3));
        assert_eq!(starfish_css::property_name("-webkit-line-clamp"), "-webkit-line-clamp");
        assert_eq!(starfish_css::property_name("--Grid-Gap"), "--Grid-Gap");
    }

    #[test]
    fn overflow_wrap_values_alias_and_inherit() {
        for (kw, want) in [
            ("normal", OverflowWrap::Normal),
            ("break-word", OverflowWrap::BreakWord),
            ("anywhere", OverflowWrap::Anywhere),
        ] {
            let (doc, t) = style("<p>x</p>", &format!("p {{ overflow-wrap: {kw} }}"));
            assert_eq!(t.computed(find(&doc, "p")).overflow_wrap, want);
        }
        // `word-wrap` is a legacy alias.
        let (doc, t) = style("<p>x</p>", "p { word-wrap: break-word }");
        assert_eq!(
            t.computed(find(&doc, "p")).overflow_wrap,
            OverflowWrap::BreakWord
        );
        // inherited.
        let (doc, t) = style(
            "<div><span>x</span></div>",
            "div { overflow-wrap: anywhere }",
        );
        assert_eq!(
            t.computed(find(&doc, "span")).overflow_wrap,
            OverflowWrap::Anywhere
        );
    }

    #[test]
    fn tab_size_number_px_and_inherit() {
        let (doc, t) = style("<p>x</p>", "p { tab-size: 4 }");
        assert_eq!(t.computed(find(&doc, "p")).tab_size, TabSize::Number(4.0));
        let (doc, t) = style("<p>x</p>", "p { tab-size: 20px }");
        assert_eq!(t.computed(find(&doc, "p")).tab_size, TabSize::Px(20.0));
        // default is Number(8.0).
        let (doc, t) = style("<p>x</p>", "");
        assert_eq!(t.computed(find(&doc, "p")).tab_size, TabSize::Number(8.0));
        // inherited.
        let (doc, t) = style("<div><span>x</span></div>", "div { tab-size: 2 }");
        assert_eq!(
            t.computed(find(&doc, "span")).tab_size,
            TabSize::Number(2.0)
        );
    }

    #[test]
    fn gradient_with_transparent_stop_keeps_two_stops() {
        let (doc, t) = style(
            "<div>x</div>",
            "div { background: linear-gradient(#000, transparent) }",
        );
        let s = t.computed(find(&doc, "div"));
        let g = match &s.background_layers[0].image {
            BgImage::Gradient(g) => g,
            other => panic!("expected gradient, got {other:?}"),
        };
        assert_eq!(g.stops.len(), 2);
        assert_eq!(g.stops[1].color.a, 0);
    }

    #[test]
    fn transform_not_inherited() {
        let (doc, t) = style(
            "<div><p>x</p></div>",
            "div { transform: rotate(45deg); transform-origin: 0 0 }",
        );
        let p = t.computed(find(&doc, "p"));
        assert!(p.transform.is_empty());
        assert_eq!(
            p.transform_origin,
            (LengthPct::Percent(50.0), LengthPct::Percent(50.0))
        );
    }

    // --- E7-M2: ::before / ::after pseudo cascade ---

    #[test]
    fn pseudo_element_matches_origin_element() {
        // `div::before` matches the <div> element itself (matcher ignores the
        // pseudo-element).
        let sheet = parse_stylesheet("div::before { content: \"x\" }");
        let doc = parse("<div>x</div>");
        assert!(matches(
            &doc,
            find(&doc, "div"),
            &sheet.rules[0].selectors[0]
        ));
    }

    #[test]
    fn pseudo_before_text_entry() {
        let (doc, t) = style("<div>x</div>", "div::before { content: \"x\" }");
        let div = find(&doc, "div");
        let (_, text) = t.pseudo(div, PseudoElement::Before).expect("before entry");
        assert_eq!(text, "x");
        assert!(t.pseudo(div, PseudoElement::After).is_none());
    }

    #[test]
    fn pseudo_none_normal_no_decl_no_entry() {
        for css in [
            "div::before { content: none }",
            "div::before { content: normal }",
            "div::before { color: red }",
        ] {
            let (doc, t) = style("<div>x</div>", css);
            assert!(
                t.pseudo(find(&doc, "div"), PseudoElement::Before).is_none(),
                "{css}"
            );
        }
    }

    #[test]
    fn pseudo_empty_string_makes_entry() {
        let (doc, t) = style("<div>x</div>", "div::before { content: \"\" }");
        let (_, text) = t
            .pseudo(find(&doc, "div"), PseudoElement::Before)
            .expect("entry for empty content");
        assert_eq!(text, "");
    }

    // E53-M2: `content: url(...)` on a pseudo → a Url content (image pseudo).
    #[test]
    fn pseudo_content_url_entry() {
        let (doc, t) = style(
            "<div>x</div>",
            "div::before { content: url(i.png) }",
        );
        let (s, text) = t
            .pseudo(find(&doc, "div"), PseudoElement::Before)
            .expect("before entry");
        assert_eq!(s.content, Content::Url("i.png".to_string()));
        // The url is carried in the content string for the box tree.
        assert_eq!(text, "i.png");
    }

    // E53-M2: a quoted url is stripped of its quotes.
    #[test]
    fn pseudo_content_url_quoted() {
        let (doc, t) = style(
            "<div>x</div>",
            "div::before { content: url(\"a/b.png\") }",
        );
        let (s, _) = t
            .pseudo(find(&doc, "div"), PseudoElement::Before)
            .expect("before entry");
        assert_eq!(s.content, Content::Url("a/b.png".to_string()));
    }

    // E53-M2: `content: none` → no generated pseudo (verify the existing rule).
    #[test]
    fn pseudo_content_none_no_entry() {
        let (doc, t) = style("<div>x</div>", "div::before { content: none }");
        assert!(t.pseudo(find(&doc, "div"), PseudoElement::Before).is_none());
    }

    // E53-M2: a mixed `"[" attr(data-y) "]"` list flattens its text parts in order.
    #[test]
    fn pseudo_content_mixed_order() {
        let (doc, t) = style(
            "<div data-y='Z'>x</div>",
            "[data-y]::before { content: \"[\" attr(data-y) \"]\" }",
        );
        let (s, text) = t
            .pseudo(find(&doc, "div"), PseudoElement::Before)
            .expect("before entry");
        assert_eq!(text, "[Z]");
        assert_eq!(s.content, Content::Text("[Z]".to_string()));
    }

    // --- E53-M3: `quotes` + open-quote/close-quote ---

    // `quotes: "«" "»"` parses to one (open, close) pair.
    #[test]
    fn quotes_one_pair_parses() {
        let (doc, t) = style("<p>x</p>", "p { quotes: \"\u{ab}\" \"\u{bb}\" }");
        let q = t.computed(find(&doc, "p")).quotes.as_ref().expect("pairs");
        assert_eq!(q.as_slice(), &[("\u{ab}".to_string(), "\u{bb}".to_string())]);
    }

    // `quotes: none` → the "none" representation (Some(empty Vec)).
    #[test]
    fn quotes_none_is_empty_pairs() {
        let (doc, t) = style("<p>x</p>", "p { quotes: none }");
        let q = t.computed(find(&doc, "p")).quotes.as_ref().expect("some");
        assert!(q.is_empty());
    }

    // `content: open-quote` parses to the `OpenQuote` item (then resolves to a
    // mark on the pseudo, but the parser classifies it as OpenQuote first).
    #[test]
    fn content_open_quote_parses() {
        use crate::properties::resolve_content;
        let doc = parse("<p>x</p>");
        let p = find(&doc, "p");
        let sheet = parse_stylesheet("p::before { content: open-quote }");
        let decl = &sheet.rules[0].declarations[0];
        let cs = crate::counters::CounterState::default();
        let mut quote = |_| String::new();
        assert_eq!(
            resolve_content(&doc, p, decl, &cs, &mut quote),
            Content::OpenQuote
        );
    }

    // A `<q>` with `q{quotes:'«' '»'}`: its ::before resolves to "«", ::after "»".
    #[test]
    fn q_before_after_use_quotes() {
        let (doc, t) = style(
            "<q>hi</q>",
            "q { quotes: \"\u{ab}\" \"\u{bb}\" }",
        );
        let q = find(&doc, "q");
        let (_, before) = t.pseudo(q, PseudoElement::Before).expect("before");
        let (_, after) = t.pseudo(q, PseudoElement::After).expect("after");
        assert_eq!(before, "\u{ab}");
        assert_eq!(after, "\u{bb}");
    }

    /// E120-M3: quote keywords among strings; a close-quote at depth 0 shows
    /// nothing; an invalid `counter()` drops its declaration.
    #[test]
    fn quotes_among_strings_and_invalid_counter() {
        let (doc, t) = style(
            "<p>x</p><q>y</q>",
            "p::before { content: open-quote \"P\" close-quote } p { quotes: '<' '>' }
             q::before { content: \"A\" } q::after { content: close-quote \"B\" }
             p::after { content: \"ok\"; content: counter(c, \".\") }",
        );
        assert_eq!(t.pseudo(find(&doc, "p"), PseudoElement::Before).unwrap().1, "<P>");
        assert_eq!(t.pseudo(find(&doc, "q"), PseudoElement::After).unwrap().1, "B");
        assert_eq!(t.pseudo(find(&doc, "p"), PseudoElement::After).unwrap().1, "ok");
    }

    // Nested `<q><q></q></q>` with two pairs: the inner ::before uses the
    // LEVEL-2 open mark, distinct from the outer's level-1 mark.
    #[test]
    fn nested_q_uses_next_level() {
        let (doc, t) = style(
            "<q id='o'>a<q id='i'>b</q>c</q>",
            "q { quotes: \"L1o\" \"L1c\" \"L2o\" \"L2c\" }",
        );
        let outer = find_id(&doc, "o");
        let inner = find_id(&doc, "i");
        let (_, o_before) = t.pseudo(outer, PseudoElement::Before).expect("o::before");
        let (_, i_before) = t.pseudo(inner, PseudoElement::Before).expect("i::before");
        assert_eq!(o_before, "L1o", "outer uses level 1");
        assert_eq!(i_before, "L2o", "inner uses level 2");
        assert_ne!(o_before, i_before);
        // close-quote pops back: outer ::after uses the level-1 close mark.
        let (_, o_after) = t.pseudo(outer, PseudoElement::After).expect("o::after");
        assert_eq!(o_after, "L1c");
    }

    // `quotes: none` → open-quote emits an empty mark.
    #[test]
    fn quotes_none_open_quote_empty() {
        let (doc, t) = style("<q>x</q>", "q { quotes: none }");
        let (_, before) = t
            .pseudo(find(&doc, "q"), PseudoElement::Before)
            .expect("before");
        assert_eq!(before, "");
    }

    // E115-M4: the UA default (`quotes: auto`) quotes `<q>` with the marks of
    // its parent's language: English without one, then by `lang`.
    #[test]
    fn q_default_quotes_from_ua() {
        for (html, mark) in [
            ("<q>x</q>", "\u{201c}"),
            ("<p lang=fr-FR><q>x</q></p>", "\u{ab}"),
            ("<p lang=ja><q lang=fr>x</q></p>", "\u{300c}"),
            ("<p lang=zh-Hant-TW><q>x</q></p>", "\u{300c}"),
        ] {
            let (doc, t) = style(html, "");
            let (_, before) = t.pseudo(find(&doc, "q"), PseudoElement::Before).expect("before");
            assert_eq!(before, mark, "{html}");
        }
    }

    // --- E35-M1: ::marker pseudo cascade ---

    #[test]
    fn marker_color_only_entry() {
        // `li::marker{color:red}` → a marker pseudo style (red), empty content.
        let (doc, t) = style(
            "<ul><li>x</li></ul>",
            "li::marker { color: red }",
        );
        let (s, text) = t
            .pseudo(find(&doc, "li"), PseudoElement::Marker)
            .expect("marker entry");
        assert_eq!(s.color, red());
        assert_eq!(text, "");
    }

    #[test]
    fn marker_content_entry() {
        // `::marker{content:"X "}` → content string carried for text replacement.
        let (doc, t) = style(
            "<ul><li>x</li></ul>",
            "li::marker { content: \"X \" }",
        );
        let (_, text) = t
            .pseudo(find(&doc, "li"), PseudoElement::Marker)
            .expect("marker entry");
        assert_eq!(text, "X ");
    }

    #[test]
    fn marker_no_rule_no_entry() {
        let (doc, t) = style("<ul><li>x</li></ul>", "li { color: red }");
        assert!(t
            .pseudo(find(&doc, "li"), PseudoElement::Marker)
            .is_none());
    }

    // --- E35-M2: ::placeholder pseudo cascade ---

    #[test]
    fn placeholder_color_only_entry() {
        // `input::placeholder{color:#06c}` → a placeholder pseudo style, empty content.
        let (doc, t) = style(
            "<input placeholder='hi'>",
            "input::placeholder { color: #06c }",
        );
        let (s, text) = t
            .pseudo(find(&doc, "input"), PseudoElement::Placeholder)
            .expect("placeholder entry");
        assert_eq!(
            s.color,
            Rgba {
                r: 0,
                g: 0x66,
                b: 0xcc,
                a: 255
            }
        );
        assert_eq!(text, "");
    }

    #[test]
    fn placeholder_does_not_take_the_color_of_the_control() {
        // E136-M7: the UA sheet has a rule, so there is always an entry.
        let (doc, t) = style("<input placeholder='hi'>", "input { color: red }");
        let (s, text) = t.pseudo(find(&doc, "input"), PseudoElement::Placeholder).unwrap();
        assert_eq!((s.color.r, text.as_str()), (0x75, ""));
    }

    // --- E35-M3: ::first-letter pseudo cascade ---

    #[test]
    fn first_line_styles_the_content_on_it() {
        // E115-M3: the host gets its pseudo; an inline in it is cascaded again
        // under it (its own color stays, `em` follows the line's font size); a
        // second block and a float get none.
        let (doc, t) = style(
            "<div><p>a <b>b</b> <i>c</i> <span style=float:left>f</span></p><section>z</section></div>",
            "div { color: green; font-size: 10px } div::first-line { color: blue; font-size: 20px } \
             i { color: green; font-size: 2em } section { display: block }",
        );
        let fl = |n| t.pseudo_style(n, PseudoElement::FirstLine);
        let blue = Rgba { r: 0, g: 0, b: 255, a: 255 };
        let green = Rgba { r: 0, g: 128, b: 0, a: 255 };
        let ps = [find(&doc, "p"), find(&doc, "section")];
        assert_eq!(fl(find(&doc, "div")).map(|s| s.color), Some(blue));
        assert_eq!(fl(ps[0]).map(|s| (s.color, s.font_size)), Some((blue, 20.0)));
        assert_eq!(fl(find(&doc, "b")).map(|s| s.color), Some(blue));
        assert_eq!(fl(find(&doc, "i")).map(|s| (s.color, s.font_size)), Some((green, 40.0)));
        assert!(fl(find(&doc, "span")).is_none() && fl(ps[1]).is_none());
        assert_eq!(t.get(find(&doc, "b")).map(|s| s.color), Some(green));
    }

    #[test]
    fn first_letter_color_only_entry() {
        // `p::first-letter{color:#c00}` → a first-letter pseudo style (red), empty content.
        let (doc, t) = style("<p>Hello</p>", "p::first-letter { color: #c00 }");
        let (s, text) = t
            .pseudo(find(&doc, "p"), PseudoElement::FirstLetter)
            .expect("first-letter entry");
        assert_eq!(
            s.color,
            Rgba {
                r: 0xcc,
                g: 0,
                b: 0,
                a: 255
            }
        );
        assert_eq!(text, "");
    }

    #[test]
    fn first_letter_no_rule_no_entry() {
        let (doc, t) = style("<p>Hello</p>", "p { color: red }");
        assert!(t
            .pseudo(find(&doc, "p"), PseudoElement::FirstLetter)
            .is_none());
    }

    // --- E56-M2: initial-letter (drop cap) ---

    #[test]
    fn initial_letter_size_only() {
        // `initial-letter: 3` on ::first-letter → Some(3.0).
        let (doc, t) = style("<p>Hello</p>", "p::first-letter { initial-letter: 3 }");
        let (s, _) = t
            .pseudo(find(&doc, "p"), PseudoElement::FirstLetter)
            .expect("first-letter entry");
        assert_eq!(s.initial_letter, Some(3.0));
    }

    #[test]
    fn initial_letter_size_and_sink() {
        // `initial-letter: 3 2` → size 3 (sink ignored, MVP).
        let (doc, t) = style("<p>Hello</p>", "p::first-letter { initial-letter: 3 2 }");
        let (s, _) = t
            .pseudo(find(&doc, "p"), PseudoElement::FirstLetter)
            .expect("first-letter entry");
        assert_eq!(s.initial_letter, Some(3.0));
    }

    #[test]
    fn initial_letter_normal_is_none() {
        let (doc, t) = style(
            "<p>Hello</p>",
            "p::first-letter { initial-letter: normal }",
        );
        let (s, _) = t
            .pseudo(find(&doc, "p"), PseudoElement::FirstLetter)
            .expect("first-letter entry");
        assert_eq!(s.initial_letter, None);
    }

    #[test]
    fn pseudo_attr_content() {
        let (doc, t) = style(
            "<span data-label='Hi'>x</span>",
            "[data-label]::before { content: attr(data-label) }",
        );
        let (_, text) = t
            .pseudo(find(&doc, "span"), PseudoElement::Before)
            .expect("entry");
        assert_eq!(text, "Hi");
    }

    #[test]
    fn pseudo_attr_missing_empty_string() {
        let (doc, t) = style(
            "<span data-x='v'>x</span>",
            "span::before { content: attr(data-missing) }",
        );
        let (_, text) = t
            .pseudo(find(&doc, "span"), PseudoElement::Before)
            .expect("entry even when attr absent");
        assert_eq!(text, "");
    }

    #[test]
    fn pseudo_string_concat() {
        let (doc, t) = style("<div>x</div>", "div::before { content: \"a\" \"b\" }");
        let (_, text) = t.pseudo(find(&doc, "div"), PseudoElement::Before).unwrap();
        assert_eq!(text, "ab");
        let (doc2, t2) = style(
            "<span data-x='v'>y</span>",
            "span::before { content: \"[\" attr(data-x) \"]\" }",
        );
        let (_, text2) = t2
            .pseudo(find(&doc2, "span"), PseudoElement::Before)
            .unwrap();
        assert_eq!(text2, "[v]");
    }

    #[test]
    fn pseudo_inherits_and_overrides_color() {
        // inherits the element's color.
        let (doc, t) = style(
            "<div>x</div>",
            "div { color: red } div::before { content: \"x\" }",
        );
        let (s, _) = t.pseudo(find(&doc, "div"), PseudoElement::Before).unwrap();
        assert_eq!(s.color, red());
        // own rule overrides.
        let (doc2, t2) = style(
            "<div>x</div>",
            "div { color: red } div::before { content: \"x\"; color: blue }",
        );
        let (s2, _) = t2
            .pseudo(find(&doc2, "div"), PseudoElement::Before)
            .unwrap();
        assert_eq!(s2.color, blue());
    }

    #[test]
    fn pseudo_specificity_class_beats_tag() {
        let (doc, t) = style(
            "<div class='c'>x</div>",
            "div::before { content: \"a\" } .c::before { content: \"b\" }",
        );
        let (_, text) = t.pseudo(find(&doc, "div"), PseudoElement::Before).unwrap();
        assert_eq!(text, "b");
    }

    // --- E7-M3: table ---

    #[test]
    fn display_table_keywords() {
        use Display::*;
        for (kw, want) in [
            ("table", Table),
            ("inline-table", InlineTable),
            ("table-row", TableRow),
            ("table-cell", TableCell),
            ("table-row-group", TableRowGroup),
            ("table-header-group", TableHeaderGroup),
            ("table-footer-group", TableFooterGroup),
            ("table-caption", TableCaption),
            ("table-column", TableColumn),
            ("table-column-group", TableColumnGroup),
        ] {
            let (doc, t) = style("<div>x</div>", &format!("div {{ display: {kw} }}"));
            assert_eq!(t.computed(find(&doc, "div")).display, want, "{kw}");
        }
    }

    #[test]
    fn border_spacing_one_and_two_lengths() {
        let (doc, t) = style("<div>x</div>", "div { border-spacing: 4px }");
        assert_eq!(t.computed(find(&doc, "div")).border_spacing, (4.0, 4.0));
        let (doc2, t2) = style("<div>x</div>", "div { border-spacing: 4px 8px }");
        assert_eq!(t2.computed(find(&doc2, "div")).border_spacing, (4.0, 8.0));
    }

    #[test]
    fn border_collapse_values() {
        let (doc, t) = style("<div>x</div>", "div { border-collapse: collapse }");
        assert_eq!(
            t.computed(find(&doc, "div")).border_collapse,
            BorderCollapse::Collapse
        );
        // default Separate.
        let (doc2, t2) = style("<div>x</div>", "div { color: red }");
        assert_eq!(
            t2.computed(find(&doc2, "div")).border_collapse,
            BorderCollapse::Separate
        );
    }

    // E40-M2
    #[test]
    fn table_layout_values() {
        let (doc, t) = style("<div>x</div>", "div { table-layout: fixed }");
        assert_eq!(
            t.computed(find(&doc, "div")).table_layout,
            TableLayout::Fixed
        );
        // default Auto.
        let (doc2, t2) = style("<div>x</div>", "div { color: red }");
        assert_eq!(
            t2.computed(find(&doc2, "div")).table_layout,
            TableLayout::Auto
        );
    }

    #[test]
    fn ua_table_displays_and_spacing() {
        let html = "<table><thead><tr><th>H</th></tr></thead>\
            <tbody><tr><td>x</td></tr></tbody></table>";
        let (doc, t) = style(html, "");
        let table = t.computed(find(&doc, "table"));
        assert_eq!(table.display, Display::Table);
        assert_eq!(table.border_spacing, (2.0, 2.0)); // UA 2px
        assert_eq!(t.computed(find(&doc, "tr")).display, Display::TableRow);
        assert_eq!(t.computed(find(&doc, "td")).display, Display::TableCell);
        assert_eq!(
            t.computed(find(&doc, "tbody")).display,
            Display::TableRowGroup
        );
        assert_eq!(
            t.computed(find(&doc, "thead")).display,
            Display::TableHeaderGroup
        );
    }

    #[test]
    fn ua_th_bold_centered() {
        let (doc, t) = style("<table><tr><th>H</th></tr></table>", "");
        let th = t.computed(find(&doc, "th"));
        assert_eq!(th.font_weight, FontWeight(700));
        assert_eq!(th.text_align, TextAlign::Center);
    }

    #[test]
    fn border_spacing_inherits_to_descendant() {
        let (doc, t) = style(
            "<table><tr><td>x</td></tr></table>",
            "table { border-spacing: 6px }",
        );
        // The table reads its own computed value.
        assert_eq!(t.computed(find(&doc, "table")).border_spacing, (6.0, 6.0));
        // And it inherits to a descendant cell.
        assert_eq!(t.computed(find(&doc, "td")).border_spacing, (6.0, 6.0));
    }

    // --- E11-M2: cascade caching (pure optimization) ---

    /// Build N `<li class='x'>` under a `<ul>`.
    fn list_items_html(n: usize) -> String {
        let mut s = String::from("<ul>");
        for _ in 0..n {
            s.push_str("<li class='x'>item</li>");
        }
        s.push_str("</ul>");
        s
    }

    /// With combinator/structural-free author CSS, the cache is ON: 100 identical
    /// `<li class='x'>` share one match result, so the full match loop runs far
    /// fewer than 100 times — yet every li still computes the same correct style.
    #[test]
    fn cascade_cache_shares_identical_list_items() {
        let html = list_items_html(100);
        let css = "li.x { color: red; font-size: 14px } ul { margin: 5px }";

        cascade::CASCADE_MATCH_CALLS.with(|c| c.set(0));
        let (doc, t) = style(&html, css);
        let calls = cascade::CASCADE_MATCH_CALLS.with(|c| c.get());

        // Sharing: well below one full match per li (the 100 li collapse to one).
        assert!(calls < 20, "expected <20 match calls, got {calls}");

        // Correctness: every li is red / 14px.
        let mut count = 0;
        let mut stack = vec![doc.root()];
        while let Some(node) = stack.pop() {
            if doc.tag_name(node) == Some("li") {
                let s = t.computed(node);
                assert_eq!(s.color, red());
                assert_eq!(s.font_size, 14.0);
                count += 1;
            }
            for c in doc.children(node) {
                stack.push(c);
            }
        }
        assert_eq!(count, 100);
    }

    /// A structural selector (`:nth-child`) disables the cache: every li runs its
    /// own full match (>= 100 calls), and the position-dependent result is still
    /// correct — even rows red, odd rows blue.
    #[test]
    fn cascade_cache_disabled_for_structural_selectors() {
        let html = list_items_html(100);
        let css = "li:nth-child(even) { color: red } li { color: blue }";

        cascade::CASCADE_MATCH_CALLS.with(|c| c.set(0));
        let (doc, t) = style(&html, css);
        let calls = cascade::CASCADE_MATCH_CALLS.with(|c| c.get());

        // No sharing: at least one full match per li.
        assert!(calls >= 100, "expected >=100 match calls, got {calls}");

        // Correctness via the original (uncached) path: 1-based even→red, odd→blue.
        let mut idx = 0;
        let mut stack = vec![doc.root()];
        // Collect li in document order.
        let mut lis = Vec::new();
        while let Some(node) = stack.pop() {
            if doc.tag_name(node) == Some("li") {
                lis.push(node);
            }
            for c in doc.children(node).into_iter().rev() {
                stack.push(c);
            }
        }
        for li in lis {
            idx += 1;
            let want = if idx % 2 == 0 { red() } else { blue() };
            assert_eq!(t.computed(li).color, want, "li #{idx}");
        }
    }

    /// A combinator in the sheet (`ul li`) also disables the cache, and the
    /// descendant match is still computed correctly.
    #[test]
    fn cascade_cache_disabled_for_combinator() {
        let (doc, t) = style("<ul><li>a</li></ul>", "ul li { color: red }");
        assert_eq!(t.computed(find(&doc, "li")).color, red());
    }

    /// Regression: an attribute referenced only INSIDE `:not(...)` must enter the
    /// cache key. `:not([hidden])` is position-independent (cache stays ON), so two
    /// otherwise-identical `<p class=x>` differing only in `hidden` must NOT share a
    /// key — else one would wrongly inherit the other's `:not([hidden])` result.
    #[test]
    fn cascade_cache_keys_on_not_attr() {
        let html = "<p class='x'>visible</p><p class='x' hidden>hidden</p>";
        let css = "p:not([hidden]) { color: red }";
        let (doc, t) = style(html, css);
        // Collect the two <p> in document order.
        let mut ps = Vec::new();
        let mut stack = vec![doc.root()];
        while let Some(node) = stack.pop() {
            if doc.tag_name(node) == Some("p") {
                ps.push(node);
            }
            for c in doc.children(node).into_iter().rev() {
                stack.push(c);
            }
        }
        assert_eq!(ps.len(), 2);
        // First <p> (no hidden) matches :not([hidden]) → red; second (hidden) does not → black.
        assert_eq!(t.computed(ps[0]).color, red(), "p without hidden → red");
        assert_eq!(t.computed(ps[1]).color, black(), "p with hidden → not red");
    }

    /// E14-M3 regression: a state pseudo-class (`:disabled`) reads the element's
    /// own `disabled` attribute, so it is position-INDEPENDENT (cache stays ON) —
    /// but two otherwise-identical `<input>` differing only in `disabled` must NOT
    /// share a cache entry, else one would inherit the other's `:disabled` result.
    #[test]
    fn cascade_cache_keys_on_disabled_state() {
        // 50 enabled + 50 disabled inputs, all otherwise identical.
        let mut html = String::new();
        for _ in 0..50 {
            html.push_str("<input class='y'>");
            html.push_str("<input class='y' disabled>");
        }
        let css = "input:disabled { color: red } input { color: blue }";

        cascade::CASCADE_MATCH_CALLS.with(|c| c.set(0));
        let (doc, t) = style(&html, css);
        let calls = cascade::CASCADE_MATCH_CALLS.with(|c| c.get());

        // Cache stays ON: the 100 inputs collapse to a handful of full matches
        // (one per distinct key — enabled vs disabled — not one per element).
        assert!(
            calls < 20,
            "expected <20 match calls (cache on), got {calls}"
        );

        // Correctness: enabled inputs are blue, disabled ones red (the author
        // `:disabled` rule wins for the disabled set). The two keys must NOT alias.
        let mut stack = vec![doc.root()];
        let mut enabled = 0;
        let mut disabled = 0;
        while let Some(n) = stack.pop() {
            if doc.tag_name(n) == Some("input") {
                if doc.get_attribute(n, "disabled").is_some() {
                    assert_eq!(t.computed(n).color, red(), "disabled input → red");
                    disabled += 1;
                } else {
                    assert_eq!(t.computed(n).color, blue(), "enabled input → blue");
                    enabled += 1;
                }
            }
            for c in doc.children(n) {
                stack.push(c);
            }
        }
        assert_eq!((enabled, disabled), (50, 50));
    }

    // --- E16-M1: :is / :where / :has cascade + cache ---

    /// `:where()` contributes zero specificity, so a competing `.cls` rule wins.
    #[test]
    fn where_zero_specificity_loses() {
        let (doc, t) = style(
            "<div id='id' class='cls'>x</div>",
            ":where(#id) { color: red } .cls { color: blue }",
        );
        assert_eq!(t.computed(find_id(&doc, "id")).color, blue());
    }

    /// A `:has(.x)` sheet disables the cache (subtree-dependent): two divs that
    /// differ only by a `.x` child get different styles, and the full match loop
    /// runs per element.
    #[test]
    fn has_disables_cache_and_distinguishes_subtrees() {
        let html = "<div id='yes'><span class='x'>a</span></div>\
                    <div id='no'><span>b</span></div>";
        let css = "div:has(.x) { color: red } div { color: blue }";

        cascade::CASCADE_MATCH_CALLS.with(|c| c.set(0));
        let (doc, t) = style(html, css);
        let calls = cascade::CASCADE_MATCH_CALLS.with(|c| c.get());

        // Cache OFF: at least one full match per element (>= the 2 divs + spans).
        assert!(calls >= 4, "expected cache off (>=4 calls), got {calls}");
        assert_eq!(t.computed(find_id(&doc, "yes")).color, red());
        assert_eq!(t.computed(find_id(&doc, "no")).color, blue());
    }

    /// E87-M5: the common UA rendering defaults. (The cache tests below fail
    /// if the UA sheet uses a pseudo-class.)
    #[test]
    fn ua_rendering_defaults() {
        let html = "<pre id=pre>x</pre><em id=em>x</em><a id=a href=/>x</a><a id=n>x</a>\
                    <del id=del>x</del><code id=code>x</code>";
        let (doc, t) = style(html, "");
        let s = |id| t.computed(find_id(&doc, id));
        assert_eq!(s("pre").white_space, WhiteSpace::Pre);
        assert_eq!(s("pre").font_family, ["monospace"]);
        assert_eq!(s("code").font_family, ["monospace"]);
        assert_eq!(s("em").font_style, FontStyle::Italic);
        let link = Rgba { r: 0, g: 0, b: 0xee, a: 255 };
        assert_eq!(s("a").color, link);
        assert_eq!(s("a").text_decoration_line, TextDecorationLine::UNDERLINE);
        assert_eq!(s("n").text_decoration_line, TextDecorationLine::NONE);
        assert_eq!(s("del").text_decoration_line, TextDecorationLine::LINE_THROUGH);
    }

    #[test]
    fn font_size_keywords_in_the_longhand() {
        let html = "<p id=a>x</p><div style='font-size:20px'><span id=b>x</span></div>";
        let (doc, t) = style(html, "#a{font-size:large} #b{font-size:smaller}");
        assert_eq!(t.computed(find_id(&doc, "a")).font_size, 18.0);
        assert!((t.computed(find_id(&doc, "b")).font_size - 20.0 / 1.2).abs() < 1e-4);
    }

    #[test]
    fn vertical_align_values_and_ua_defaults() {
        use crate::computed::VerticalAlign;
        let html = "<table><tr><td id=td>x</td></tr></table><sub id=sub>x</sub>\
                    <span id=len>x</span><span id=pct>x</span><img id=mid>";
        let css = "#len{vertical-align:-2px} #pct{vertical-align:50%} \
                   #mid{vertical-align:middle}";
        let (doc, t) = style(html, css);
        let s = |id| t.computed(find_id(&doc, id)).vertical_align.clone();
        // td inherits `middle` from its row (UA).
        assert_eq!(s("td"), VerticalAlign::Middle);
        assert_eq!(s("sub"), VerticalAlign::Sub);
        assert_eq!(s("len"), VerticalAlign::Length(Length::Px(-2.0)));
        assert_eq!(s("pct"), VerticalAlign::Length(Length::Percent(50.0)));
        assert_eq!(s("mid"), VerticalAlign::Middle);
    }

    /// `:is(.a, .b)` with only plain compounds keeps the cache ON (low calls).
    #[test]
    fn is_plain_keeps_cache_on() {
        let html = list_items_html(100);
        // every li has class x; :is(.x, .y) matches via .x.
        let css = "li:is(.x, .y) { color: red }";

        cascade::CASCADE_MATCH_CALLS.with(|c| c.set(0));
        let (doc, t) = style(&html, css);
        let calls = cascade::CASCADE_MATCH_CALLS.with(|c| c.get());

        assert!(calls < 20, "expected cache on (<20 calls), got {calls}");
        let mut count = 0;
        let mut stack = vec![doc.root()];
        while let Some(n) = stack.pop() {
            if doc.tag_name(n) == Some("li") {
                assert_eq!(t.computed(n).color, red());
                count += 1;
            }
            for c in doc.children(n) {
                stack.push(c);
            }
        }
        assert_eq!(count, 100);
    }

    /// Regression (mirror of `cascade_cache_keys_on_not_attr`): an attribute
    /// referenced only inside `:is([data-x])` must enter the cache key, so two
    /// `<p class=x>` differing only in `data-x` do NOT share a result.
    #[test]
    fn is_attr_keys_the_cache() {
        let html = "<p class='x' data-x>has</p><p class='x'>none</p>";
        let css = "p:is([data-x]) { color: red }";
        let (doc, t) = style(html, css);
        let mut ps = Vec::new();
        let mut stack = vec![doc.root()];
        while let Some(node) = stack.pop() {
            if doc.tag_name(node) == Some("p") {
                ps.push(node);
            }
            for c in doc.children(node).into_iter().rev() {
                stack.push(c);
            }
        }
        assert_eq!(ps.len(), 2);
        assert_eq!(t.computed(ps[0]).color, red(), "p with data-x → red");
        assert_eq!(
            t.computed(ps[1]).color,
            black(),
            "p without data-x → not red"
        );
    }

    // --- E16-M1: CSS counters ---

    /// Collect the `::before` content text of every element with a given tag, in
    /// document order.
    fn before_texts(doc: &Document, t: &StyledTree, tag: &str) -> Vec<String> {
        let mut out = Vec::new();
        let mut stack = vec![doc.root()];
        // collect in document order
        let mut nodes = Vec::new();
        while let Some(n) = stack.pop() {
            nodes.push(n);
            for c in doc.children(n).into_iter().rev() {
                stack.push(c);
            }
        }
        for n in nodes {
            if doc.tag_name(n) == Some(tag) {
                if let Some((_, text)) = t.pseudo(n, PseudoElement::Before) {
                    out.push(text.clone());
                }
            }
        }
        out
    }

    #[test]
    fn counter_decimal_sequence() {
        let (doc, t) = style(
            "<ol><li>a</li><li>b</li><li>c</li></ol>",
            "ol { counter-reset: item } li { counter-increment: item } \
             li::before { content: counter(item) \". \" }",
        );
        assert_eq!(before_texts(&doc, &t, "li"), ["1. ", "2. ", "3. "]);
    }

    #[test]
    fn a_pseudo_element_changes_counters_itself() {
        let html = "<body><h2>a</h2><h2>b</h2><h2 class=s>c</h2><h2>d</h2></body>";
        let css = "body { counter-reset: n } h2::before { counter-increment: n; content: counter(n) }
                   .s::before { counter-set: n 8 }";
        let (doc, t) = style(html, css);
        assert_eq!(before_texts(&doc, &t, "h2"), ["1", "2", "8", "9"]);
        // Without a box there is nothing to count.
        let css = "h2::before { counter-increment: n; content: none } h2::after { content: counter(n) }";
        let (doc, t) = style(html, css);
        let h2 = find(&doc, "h2");
        assert_eq!(t.pseudo(h2, PseudoElement::After).unwrap().1, "0");
        let css = "h2::before { counter-increment: n; content: 'x'; display: none }
                   h2::after { content: counter(n) counter(n, none) '.' }";
        let (doc, t) = style(html, css);
        let h2 = find(&doc, "h2");
        assert_eq!(t.pseudo(h2, PseudoElement::After).unwrap().1, "0.");
    }

    #[test]
    fn counter_lower_roman_style() {
        let (doc, t) = style(
            "<ol><li>a</li><li>b</li><li>c</li></ol>",
            "ol { counter-reset: item } li { counter-increment: item } \
             li::before { content: counter(item, lower-roman) }",
        );
        assert_eq!(before_texts(&doc, &t, "li"), ["i", "ii", "iii"]);
    }

    #[test]
    fn counters_nested_join() {
        // Nested ordered lists: outer item 1 contains items 1.1 / 1.2.
        let (doc, t) = style(
            "<ol><li>a<ol><li>a1</li><li>a2</li></ol></li><li>b</li></ol>",
            "ol { counter-reset: item } li { counter-increment: item } \
             li::before { content: counters(item, \".\") \" \" }",
        );
        // document order: outer li#1, inner li#1, inner li#2, outer li#2.
        assert_eq!(before_texts(&doc, &t, "li"), ["1 ", "1.1 ", "1.2 ", "2 "]);
    }

    #[test]
    fn counter_reset_scope_does_not_leak_to_siblings() {
        // A counter reset inside one subtree must be popped before the sibling,
        // but increments on the OUTER scope persist across siblings.
        let (doc, t) = style(
            "<ol><li>a</li><li>b</li></ol>",
            "ol { counter-reset: item } li { counter-increment: item } \
             li::before { content: counter(item) }",
        );
        assert_eq!(before_texts(&doc, &t, "li"), ["1", "2"]);
    }

    // --- E13-M2: calc() ---

    #[test]
    fn calc_width_percent_minus_px() {
        let (doc, t) = style("<p>x</p>", "p { width: calc(100% - 20px) }");
        assert_eq!(
            t.computed(find(&doc, "p")).width,
            Length::Calc {
                px: -20.0,
                percent: 100.0
            }
        );
    }

    #[test]
    fn calc_nested() {
        let (doc, t) = style("<p>x</p>", "p { width: calc(calc(50% - 10px) + 5px) }");
        assert_eq!(
            t.computed(find(&doc, "p")).width,
            Length::Calc {
                px: -5.0,
                percent: 50.0
            }
        );
    }

    #[test]
    fn calc_pure_percent_normalizes() {
        let (doc, t) = style("<p>x</p>", "p { width: calc(100% / 2) }");
        assert_eq!(t.computed(find(&doc, "p")).width, Length::Percent(50.0));
    }

    #[test]
    fn calc_em_folds_to_px() {
        // p font-size defaults to 16 → 1em = 16px.
        let (doc, t) = style("<p>x</p>", "p { margin-left: calc(10px + 1em) }");
        assert_eq!(t.computed(find(&doc, "p")).margin_left, Length::Px(26.0));
    }

    #[test]
    fn calc_font_size_percent_plus_px() {
        // parent (body) font-size 16 → calc(100% + 4px) = 20.
        let (doc, t) = style("<p>x</p>", "p { font-size: calc(100% + 4px) }");
        assert_eq!(t.computed(find(&doc, "p")).font_size, 20.0);
    }

    #[test]
    fn calc_type_error_is_noop() {
        // 50% * 50% is invalid → width left at initial Auto.
        let (doc, t) = style("<p>x</p>", "p { width: calc(50% * 50%) }");
        assert_eq!(t.computed(find(&doc, "p")).width, Length::Auto);
    }

    #[test]
    fn calc_div_by_zero_is_noop() {
        let (doc, t) = style("<p>x</p>", "p { width: calc(10px / 0) }");
        assert_eq!(t.computed(find(&doc, "p")).width, Length::Auto);
    }

    // --- E24-M1: min/max/clamp/round/mod/rem ---

    #[test]
    fn clamp_width_mixing_px_percent_survives_as_math() {
        let (doc, t) = style("<p>x</p>", "p { width: clamp(200px, 50%, 600px) }");
        match &t.computed(find(&doc, "p")).width {
            Length::Math(m) => {
                assert_eq!(m.resolve(300.0), 200.0);
                assert_eq!(m.resolve(1000.0), 500.0);
                assert_eq!(m.resolve(2000.0), 600.0);
            }
            other => panic!("expected Length::Math, got {other:?}"),
        }
    }

    #[test]
    fn min_pure_px_folds_to_px() {
        let (doc, t) = style("<p>x</p>", "p { width: min(100px, 200px) }");
        assert_eq!(t.computed(find(&doc, "p")).width, Length::Px(100.0));
    }

    #[test]
    fn min_pure_percent_folds_to_percent() {
        let (doc, t) = style("<p>x</p>", "p { width: min(10%, 20%) }");
        assert_eq!(t.computed(find(&doc, "p")).width, Length::Percent(10.0));
    }

    #[test]
    fn font_size_clamp_folds_to_px() {
        // parent (body) font-size 16 → clamp(12px, 50%, 20px) = max(12, min(8, 20)) = 12.
        let (doc, t) = style("<p>x</p>", "p { font-size: clamp(12px, 50%, 20px) }");
        assert_eq!(t.computed(find(&doc, "p")).font_size, 12.0);
    }

    #[test]
    fn round_folds_to_px() {
        let (doc, t) = style("<p>x</p>", "p { width: round(105px, 10px) }");
        assert_eq!(t.computed(find(&doc, "p")).width, Length::Px(110.0));
    }

    #[test]
    fn round_unsupported_strategy_is_noop() {
        let (doc, t) = style("<p>x</p>", "p { width: round(up, 105px, 10px) }");
        assert_eq!(t.computed(find(&doc, "p")).width, Length::Auto);
    }

    #[test]
    fn mod_with_percent_is_noop() {
        let (doc, t) = style("<p>x</p>", "p { width: mod(50%, 10px) }");
        assert_eq!(t.computed(find(&doc, "p")).width, Length::Auto);
    }

    #[test]
    fn clamp_bad_arity_is_noop() {
        let (doc, t) = style("<p>x</p>", "p { width: clamp(1px, 2px) }");
        assert_eq!(t.computed(find(&doc, "p")).width, Length::Auto);
    }

    #[test]
    fn min_in_px_only_context_requires_pure_px() {
        // border-width can't take a %: min(2px, 4px) folds to 2px, while
        // min(2px, 1%) is dropped (width left at the initial `medium`).
        let (doc, t) = style(
            "<p>x</p>",
            "p { border-style: solid; border-width: min(2px, 4px) }",
        );
        assert_eq!(t.computed(find(&doc, "p")).border_top_width, 2.0);
        let (doc, t) = style(
            "<p>x</p>",
            "p { border-style: solid; border-width: min(2px, 1%) }",
        );
        assert_eq!(t.computed(find(&doc, "p")).border_top_width, 3.0);
    }

    // --- E13-M2: custom properties + var() ---

    #[test]
    fn var_basic() {
        let (doc, t) = style("<p>x</p>", "p { --c: red; color: var(--c) }");
        assert_eq!(t.computed(find(&doc, "p")).color, red());
    }

    #[test]
    fn var_fallback_used() {
        let (doc, t) = style("<p>x</p>", "p { color: var(--missing, blue) }");
        assert_eq!(t.computed(find(&doc, "p")).color, blue());
    }

    #[test]
    fn var_unresolved_no_fallback_invalid() {
        // No `--missing`, no fallback → declaration invalid → initial black.
        let (doc, t) = style("<p>x</p>", "p { color: var(--missing) }");
        assert_eq!(t.computed(find(&doc, "p")).color, black());
    }

    #[test]
    fn var_inherited_from_parent() {
        let (doc, t) = style(
            "<div><p>x</p></div>",
            "div { --c: red } p { color: var(--c) }",
        );
        assert_eq!(t.computed(find(&doc, "p")).color, red());
    }

    #[test]
    fn var_holding_calc() {
        let (doc, t) = style("<p>x</p>", "p { --w: calc(50% + 10px); width: var(--w) }");
        assert_eq!(
            t.computed(find(&doc, "p")).width,
            Length::Calc {
                px: 10.0,
                percent: 50.0
            }
        );
    }

    #[test]
    fn var_nested_reference() {
        let (doc, t) = style(
            "<p>x</p>",
            "p { --a: 10px; --b: var(--a); margin-left: var(--b) }",
        );
        assert_eq!(t.computed(find(&doc, "p")).margin_left, Length::Px(10.0));
    }

    #[test]
    fn var_cycle_is_noop() {
        // --a and --b reference each other; width:var(--a) → invalid, no panic.
        let (doc, t) = style(
            "<p>x</p>",
            "p { --a: var(--b); --b: var(--a); width: var(--a) }",
        );
        assert_eq!(t.computed(find(&doc, "p")).width, Length::Auto);
    }

    #[test]
    fn custom_prop_case_sensitive() {
        // `--C` (uppercase) is a distinct property from `--c`; var(--c) misses.
        let (doc, t) = style("<p>x</p>", "p { --C: red; color: var(--c, blue) }");
        assert_eq!(t.computed(find(&doc, "p")).color, blue());
    }

    // --- E13-M3: @media queries + viewport units ---

    /// Style a page at an explicit viewport.
    fn style_vp(html: &str, css: &str, vp: Viewport) -> (Document, StyledTree) {
        let doc = parse(html);
        let sheet = parse_stylesheet(css);
        let tree = style_tree_vp(&doc, &[sheet], vp);
        (doc, tree)
    }

    #[test]
    fn media_max_width_applies_only_when_narrow() {
        let css = "p { color: black } @media (max-width:500px) { p { color: red } }";
        // vp width 400 ≤ 500 → applies.
        let (d, t) = style_vp("<p>x</p>", css, Viewport::from_width(400.0));
        assert_eq!(t.computed(find(&d, "p")).color, red());
        // vp width 600 > 500 → not applied (stays black).
        let (d2, t2) = style_vp("<p>x</p>", css, Viewport::from_width(600.0));
        assert_eq!(t2.computed(find(&d2, "p")).color, black());
    }

    #[test]
    fn media_min_width_applies() {
        let css = "@media (min-width:500px) { p { color: red } }";
        let (d, t) = style_vp("<p>x</p>", css, Viewport::from_width(800.0));
        assert_eq!(t.computed(find(&d, "p")).color, red());
        let (d2, t2) = style_vp("<p>x</p>", css, Viewport::from_width(400.0));
        assert_eq!(t2.computed(find(&d2, "p")).color, black());
    }

    #[test]
    fn media_and_both_must_hold() {
        let css = "@media screen and (min-width:400px) and (max-width:900px) \
                   { p { color: red } }";
        let (d, t) = style_vp("<p>x</p>", css, Viewport::from_width(800.0));
        assert_eq!(t.computed(find(&d, "p")).color, red());
        // width 1000 fails the max-width branch.
        let (d2, t2) = style_vp("<p>x</p>", css, Viewport::from_width(1000.0));
        assert_eq!(t2.computed(find(&d2, "p")).color, black());
    }

    #[test]
    fn media_comma_or_matches_either() {
        let css = "@media (max-width:300px), (min-width:700px) { p { color: red } }";
        // 800 ≥ 700 → second branch matches.
        let (d, t) = style_vp("<p>x</p>", css, Viewport::from_width(800.0));
        assert_eq!(t.computed(find(&d, "p")).color, red());
        // 500 matches neither.
        let (d2, t2) = style_vp("<p>x</p>", css, Viewport::from_width(500.0));
        assert_eq!(t2.computed(find(&d2, "p")).color, black());
    }

    #[test]
    fn media_not_screen_never_matches_on_screen() {
        let css = "@media not screen { p { color: red } }";
        let (d, t) = style_vp("<p>x</p>", css, Viewport::from_width(800.0));
        assert_eq!(t.computed(find(&d, "p")).color, black());
    }

    #[test]
    fn media_orientation_portrait() {
        // Build a portrait viewport directly (height > width).
        let css = "@media (orientation:portrait) { p { color: red } }";
        let portrait = Viewport {
            width: 400.0,
            height: 800.0,
            ..Default::default()
        };
        let (d, t) = style_vp("<p>x</p>", css, portrait);
        assert_eq!(t.computed(find(&d, "p")).color, red());
        // landscape (4:3 default) → no match.
        let (d2, t2) = style_vp("<p>x</p>", css, Viewport::from_width(800.0));
        assert_eq!(t2.computed(find(&d2, "p")).color, black());
    }

    #[test]
    fn media_source_order_interleave_green_wins() {
        // p{red}, then @media(match){p{blue}}, then p{green}: the green is LAST
        // in true source order so it wins (the media block sorts at its
        // source_index, BEFORE the later top-level green rule).
        let css = "p { color: red } \
                   @media (min-width:100px) { p { color: blue } } \
                   p { color: green }";
        let (d, t) = style_vp("<p>x</p>", css, Viewport::from_width(800.0));
        assert_eq!(t.computed(find(&d, "p")).color, green());
    }

    #[test]
    fn viewport_units_width_height() {
        // width:50vw at vp 800 → Px(400); height:50vh at vp 800×600 → Px(300).
        let (d, t) = style_vp(
            "<p>x</p>",
            "p { width: 50vw; height: 50vh }",
            Viewport::from_width(800.0),
        );
        let p = t.computed(find(&d, "p"));
        assert_eq!(p.width, Length::Px(400.0));
        assert_eq!(p.height, Length::Px(300.0));
    }

    #[test]
    fn viewport_units_vmin_vmax() {
        // vp 800×600: 10vmin = 60, 10vmax = 80.
        let (d, t) = style_vp(
            "<p>x</p>",
            "p { width: 10vmin; height: 10vmax }",
            Viewport::from_width(800.0),
        );
        let p = t.computed(find(&d, "p"));
        assert_eq!(p.width, Length::Px(60.0));
        assert_eq!(p.height, Length::Px(80.0));
    }

    #[test]
    fn viewport_unit_in_calc() {
        // calc(50vw - 10px) at vp 800 → Px(390).
        let (d, t) = style_vp(
            "<p>x</p>",
            "p { width: calc(50vw - 10px) }",
            Viewport::from_width(800.0),
        );
        assert_eq!(t.computed(find(&d, "p")).width, Length::Px(390.0));
    }

    #[test]
    fn font_size_vw() {
        // font-size:5vw at vp 800 → 40px.
        let (d, t) = style_vp(
            "<p>x</p>",
            "p { font-size: 5vw }",
            Viewport::from_width(800.0),
        );
        assert_eq!(t.computed(find(&d, "p")).font_size, 40.0);
    }

    // --- E24-M2: @supports ---

    #[test]
    fn supports_supported_decl_applies() {
        let css = "@supports (display: grid) { p { color: blue } }";
        let (d, t) = style("<p>x</p>", css);
        assert_eq!(t.computed(find(&d, "p")).color, blue());
    }

    #[test]
    fn supports_unsupported_decl_does_not_apply() {
        let css = "@supports (display: nonsense) { p { color: blue } }";
        let (d, t) = style("<p>x</p>", css);
        assert_eq!(t.computed(find(&d, "p")).color, black());
    }

    /// E152-M1: how sheets ask for variable fonts.
    #[test]
    fn supports_font_settings() {
        for (condition, holds) in [
            ("font-variation-settings: normal", true),
            ("font-variation-settings: 'wght' 700", true),
            ("font-variation-settings: thick", false),
            ("font-feature-settings: normal", true),
            ("font-stretch: normal", true),
            ("font-optical-sizing: auto", true),
            ("font-synthesis: none", true),
            ("font-synthesis: thick", false),
        ] {
            let p = font_p(&format!("@supports ({condition}) {{ p {{ font-size: 7px }} }}"));
            assert_eq!(p.font_size == 7.0, holds, "{condition}");
        }
    }

    #[test]
    fn supports_not_and_or() {
        // not (unsupported) → matches.
        let (d, t) = style(
            "<p>x</p>",
            "@supports not (display: nonsense) { p { color: blue } }",
        );
        assert_eq!(t.computed(find(&d, "p")).color, blue());
        // and: one unsupported branch fails the whole condition.
        let (d2, t2) = style(
            "<p>x</p>",
            "@supports (display: block) and (display: nonsense) { p { color: blue } }",
        );
        assert_eq!(t2.computed(find(&d2, "p")).color, black());
        // or: one supported branch suffices.
        let (d3, t3) = style(
            "<p>x</p>",
            "@supports (display: nonsense) or (width: 10px) { p { color: blue } }",
        );
        assert_eq!(t3.computed(find(&d3, "p")).color, blue());
    }

    #[test]
    fn supports_source_order_interleave() {
        // A matching @supports block sorts at its source position: the later
        // top-level rule wins the tie.
        let css = "@supports (width: 10px) { p { color: blue } } p { color: green }";
        let (d, t) = style("<p>x</p>", css);
        assert_eq!(t.computed(find(&d, "p")).color, green());
    }

    #[test]
    fn media_and_supports_adjacent_at_ordinal_order() {
        // Two adjacent at-blocks share source_index 0; at_ordinal keeps their
        // source order, so the LATER block wins the tie — in both arrangements.
        let css = "@media (min-width:100px) { p { color: red } } \
                   @supports (width: 10px) { p { color: blue } }";
        let (d, t) = style_vp("<p>x</p>", css, Viewport::from_width(800.0));
        assert_eq!(t.computed(find(&d, "p")).color, blue());

        let css2 = "@supports (width: 10px) { p { color: blue } } \
                    @media (min-width:100px) { p { color: red } }";
        let (d2, t2) = style_vp("<p>x</p>", css2, Viewport::from_width(800.0));
        assert_eq!(t2.computed(find(&d2, "p")).color, red());
    }

    // --- E24-M2: @layer ---

    /// E151-M16: `@media` in a layer applies (Tailwind's `md:`), a layer has one place
    /// among those of all sheets, and what a layer has itself wins over layers in it.
    #[test]
    fn layers_hold_conditions_and_span_sheets() {
        let color = |sheets: &[&str]| {
            let doc = parse("<p>x</p>");
            let sheets: Vec<_> = sheets.iter().map(|s| starfish_css::parse_stylesheet(s)).collect();
            let t = style_tree_vp(&doc, &sheets, Viewport::from_width(800.0));
            t.computed(find(&doc, "p")).color
        };
        let blue = Rgba { r: 0, g: 0, b: 255, a: 255 };
        let css = "@layer u { p{color:blue} @media (width >= 700px) { p{color:red} }\
                   @media print { p{color:blue} } }";
        assert_eq!(color(&[css]), red());
        let (b, a) = ("@layer b { p{color:red} }", "@layer a { p{color:blue} }");
        assert_eq!(color(&[&format!("@media screen {{ @layer a, b; {b} {a} }}")]), red());
        assert_eq!(color(&["@layer a, b;", b, a]), red());
        assert_eq!(color(&["@layer a { p{color:red} @layer b { p{color:blue} } }"]), red());
        assert_eq!(color(&["@layer a { p{color:red} } @layer { p{color:blue} }"]), blue);
    }

    #[test]
    fn layer_order_beats_source_order() {
        // `@layer base, theme;` declares theme later → theme wins even though
        // its block appears BEFORE base's in source.
        let css = "@layer base, theme; \
                   @layer theme { p { color: blue } } \
                   @layer base { p { color: red } }";
        let (d, t) = style("<p>x</p>", css);
        assert_eq!(t.computed(find(&d, "p")).color, blue());
    }

    #[test]
    fn unlayered_beats_layered() {
        // Unlayered author styles beat any layered style (normal declarations),
        // regardless of source position.
        let css = "p { color: green } @layer base { p { color: red } }";
        let (d, t) = style("<p>x</p>", css);
        assert_eq!(t.computed(find(&d, "p")).color, green());
        let css2 = "@layer base { p { color: red } } p { color: green }";
        let (d2, t2) = style("<p>x</p>", css2);
        assert_eq!(t2.computed(find(&d2, "p")).color, green());
    }

    #[test]
    fn important_inverts_layer_order() {
        // Among !important declarations EARLIER layers win: base beats theme.
        let css = "@layer base, theme; \
                   @layer base { p { color: red !important } } \
                   @layer theme { p { color: blue !important } }";
        let (d, t) = style("<p>x</p>", css);
        assert_eq!(t.computed(find(&d, "p")).color, red());
    }

    #[test]
    fn layered_important_beats_unlayered_important() {
        let css = "@layer base { p { color: red !important } } \
                   p { color: blue !important }";
        let (d, t) = style("<p>x</p>", css);
        assert_eq!(t.computed(find(&d, "p")).color, red());
    }

    // --- E17-M1: timing + interpolation ---

    /// Style a page, then run the animation pass at clock `t` (seconds).
    fn style_at(html: &str, css: &str, t: f32) -> (Document, StyledTree) {
        let doc = parse(html);
        let sheet = parse_stylesheet(css);
        let vp = Viewport::from_width(800.0);
        let mut tree = style_tree_vp(&doc, std::slice::from_ref(&sheet), vp);
        apply_animations(&doc, std::slice::from_ref(&sheet), &mut tree, t, vp);
        (doc, tree)
    }

    #[test]
    fn easing_eval_table() {
        // Linear is the identity.
        assert_eq!(Easing::Linear.eval(0.3), 0.3);
        // ease endpoints.
        let ease = Easing::CubicBezier(0.25, 0.1, 0.25, 1.0);
        assert_eq!(ease.eval(0.0), 0.0);
        assert_eq!(ease.eval(1.0), 1.0);
        // steps(2, end): t=0.4 → 0, t=0.6 → 0.5.
        let s = Easing::Steps(2, JumpTerm::End);
        assert_eq!(s.eval(0.4), 0.0);
        assert_eq!(s.eval(0.6), 0.5);
        // cubic-bezier monotonic over a sweep.
        let mut prev = 0.0;
        for i in 0..=10 {
            let v = ease.eval(i as f32 / 10.0);
            assert!(v >= prev - 1e-4, "non-monotonic at {i}: {v} < {prev}");
            prev = v;
        }
    }

    #[test]
    fn linear_points_eval_interpolates() {
        // E59-M2: piecewise-linear through (0,0),(0.25,0.5),(1,1).
        let lp = Easing::LinearPoints(
            vec![(0.0, 0.0), (0.25, 0.5), (1.0, 1.0)].into_boxed_slice(),
        );
        // At the explicit control point input 0.25 → output 0.5.
        assert!((lp.eval(0.25) - 0.5).abs() < 1e-6, "{}", lp.eval(0.25));
        // Midway up the first segment: input 0.125 → 0.25.
        assert!((lp.eval(0.125) - 0.25).abs() < 1e-6, "{}", lp.eval(0.125));
        // Endpoints and out-of-range clamp to the first/last output.
        assert!((lp.eval(0.0) - 0.0).abs() < 1e-6);
        assert!((lp.eval(1.0) - 1.0).abs() < 1e-6);
        assert!((lp.eval(-1.0) - 0.0).abs() < 1e-6);
        assert!((lp.eval(2.0) - 1.0).abs() < 1e-6);
    }

    #[test]
    fn steps_jump_terms_endpoints() {
        // E59-M2: each jump term at t=0 / t→1.
        let end = Easing::Steps(4, JumpTerm::End);
        assert_eq!(end.eval(0.0), 0.0);
        assert_eq!(end.eval(1.0), 1.0);
        // jump-start jumps immediately: t=0 → 1/4.
        let start = Easing::Steps(4, JumpTerm::Start);
        assert!((start.eval(0.0) - 0.25).abs() < 1e-6, "{}", start.eval(0.0));
        assert_eq!(start.eval(1.0), 1.0);
        // jump-both: a step at both ends. At t=0 it is 1/(n+1), and it differs
        // from jump-end at both endpoints.
        let both = Easing::Steps(4, JumpTerm::Both);
        assert!((both.eval(0.0) - 0.2).abs() < 1e-6, "{}", both.eval(0.0));
        assert_eq!(both.eval(1.0), 1.0);
        assert_ne!(both.eval(0.0), end.eval(0.0));
        assert_ne!(both.eval(0.99), end.eval(0.99));
        // jump-none: no step at either end; t=0 → 0, last value reached only at 1.
        let none = Easing::Steps(4, JumpTerm::None);
        assert_eq!(none.eval(0.0), 0.0);
        assert_eq!(none.eval(1.0), 1.0);
        // Over n=4 with no end jumps, the interior step at t in [0.5,0.75) is
        // floor(t*4)/(4-1) = 2/3.
        assert!((none.eval(0.6) - 2.0 / 3.0).abs() < 1e-6, "{}", none.eval(0.6));
    }

    #[test]
    fn cubic_bezier_solver_matches_reference() {
        // `ease` at t=0.5 resolves to ~0.802 (verified against a bisection
        // ground truth); the Newton/bisection solver must land close.
        let ease = Easing::CubicBezier(0.25, 0.1, 0.25, 1.0);
        assert!((ease.eval(0.5) - 0.8024).abs() < 1e-2, "{}", ease.eval(0.5));
        // ease-in at t=0.5 < linear 0.5 (slow start).
        let ein = Easing::CubicBezier(0.42, 0.0, 1.0, 1.0);
        assert!(ein.eval(0.5) < 0.5, "{}", ein.eval(0.5));
    }

    #[test]
    fn animation_opacity_fade() {
        let css = "div { animation: fade 10s linear } \
                   @keyframes fade { from { opacity: 0 } to { opacity: 1 } }";
        // t=0 → 0 (p = ease(0) = 0).
        let (d0, t0) = style_at("<div>x</div>", css, 0.0);
        assert_eq!(t0.computed(find(&d0, "div")).opacity, 0.0);
        // t=5 → 0.5.
        let (d5, t5) = style_at("<div>x</div>", css, 5.0);
        assert!((t5.computed(find(&d5, "div")).opacity - 0.5).abs() < 1e-3);
        // t=10 → 1.
        let (d10, t10) = style_at("<div>x</div>", css, 10.0);
        assert_eq!(t10.computed(find(&d10, "div")).opacity, 1.0);
    }

    #[test]
    fn animation_color_midpoint() {
        let css = "div { animation: c 10s linear } \
                   @keyframes c { from { color: #000000 } to { color: #ffffff } }";
        let (d, t) = style_at("<div>x</div>", css, 5.0);
        let c = t.computed(find(&d, "div")).color;
        assert_eq!((c.r, c.g, c.b), (128, 128, 128));
    }

    #[test]
    fn animation_width_length_midpoint() {
        let css = "div { animation: grow 10s linear } \
                   @keyframes grow { from { width: 100px } to { width: 200px } }";
        let (d, t) = style_at("<div>x</div>", css, 5.0);
        assert_eq!(t.computed(find(&d, "div")).width, Length::Px(150.0));
    }

    #[test]
    fn animation_no_keyframes_match_untouched() {
        // animation references a missing @keyframes → left at initial.
        let (d, t) = style_at("<div>x</div>", "div { animation: gone 10s linear }", 5.0);
        assert_eq!(t.computed(find(&d, "div")).opacity, 1.0);
    }

    #[test]
    fn animation_longhands_compose() {
        let css = "div { animation-name: fade; animation-duration: 4s; \
                   animation-timing-function: linear } \
                   @keyframes fade { from { opacity: 0 } to { opacity: 1 } }";
        let (d, t) = style_at("<div>x</div>", css, 1.0);
        // 1/4 of the way through, linear → 0.25.
        assert!((t.computed(find(&d, "div")).opacity - 0.25).abs() < 1e-3);
    }

    // --- E17-M2: full timing + transform interpolation ---

    #[test]
    fn animation_delay_shifts_start() {
        // Negative delay advances the start: at t=0 the anim is already 2s in
        // (2/10 = 0.2 progress).
        let css = "div { animation: fade 10s linear -2s } \
                   @keyframes fade { from { opacity: 0 } to { opacity: 1 } }";
        let (d, t) = style_at("<div>x</div>", css, 0.0);
        assert!((t.computed(find(&d, "div")).opacity - 0.2).abs() < 1e-3);
    }

    #[test]
    fn animation_infinite_samples_mid_iteration() {
        // infinite iteration count, large clock → wraps into a mid-iteration
        // sample. At t=25s, 10s linear from→to: raw=2.5, iter=2, local=0.5.
        let css = "div { animation: fade 10s linear infinite } \
                   @keyframes fade { from { opacity: 0 } to { opacity: 1 } }";
        let (d, t) = style_at("<div>x</div>", css, 25.0);
        assert!((t.computed(find(&d, "div")).opacity - 0.5).abs() < 1e-3);
    }

    #[test]
    fn animation_alternate_odd_iteration_reverses() {
        // alternate: odd iteration runs backwards. At t=15s (10s, 2 iters):
        // raw=1.5, iter=1 (odd) → local 0.5 reversed → 0.5 (symmetric), so use
        // t=12s: raw=1.2, iter=1 odd → 1-0.2 = 0.8.
        let css = "div { animation: fade 10s linear 2 alternate } \
                   @keyframes fade { from { opacity: 0 } to { opacity: 1 } }";
        let (d, t) = style_at("<div>x</div>", css, 12.0);
        assert!(
            (t.computed(find(&d, "div")).opacity - 0.8).abs() < 1e-3,
            "{}",
            t.computed(find(&d, "div")).opacity
        );
    }

    #[test]
    fn animation_fill_none_pre_start_uses_base() {
        // fill-mode none (default), positive delay: before start the base value
        // wins (initial opacity 1.0, NOT the 0% frame).
        let css = "div { animation: fade 10s linear 5s } \
                   @keyframes fade { from { opacity: 0 } to { opacity: 1 } }";
        let (d, t) = style_at("<div>x</div>", css, 1.0);
        assert_eq!(t.computed(find(&d, "div")).opacity, 1.0);
    }

    #[test]
    fn animation_fill_backwards_pre_start_holds_first_frame() {
        // fill backwards: before start, holds the 0% frame.
        let css = "div { animation: fade 10s linear 5s backwards } \
                   @keyframes fade { from { opacity: 0 } to { opacity: 1 } }";
        let (d, t) = style_at("<div>x</div>", css, 1.0);
        assert_eq!(t.computed(find(&d, "div")).opacity, 0.0);
    }

    #[test]
    fn animation_fill_forwards_post_end_holds_last_frame() {
        // fill forwards: after end, holds the 100% frame.
        let css = "div { animation: fade 10s linear 1 forwards } \
                   @keyframes fade { from { opacity: 0 } to { opacity: 1 } }";
        let (d, t) = style_at("<div>x</div>", css, 50.0);
        assert_eq!(t.computed(find(&d, "div")).opacity, 1.0);
    }

    #[test]
    fn animation_fill_none_post_end_uses_base() {
        // fill none: well after the end, the base value wins again.
        let css = "div { animation: fade 10s linear 1 } \
                   @keyframes fade { from { opacity: 0 } to { opacity: 1 } }";
        let (d, t) = style_at("<div>x</div>", css, 50.0);
        assert_eq!(t.computed(find(&d, "div")).opacity, 1.0);
    }

    #[test]
    fn animation_three_stops_mid_sample() {
        // 0%/50%/100% offsets; at t=2.5s of a 10s anim, p=0.25, which is the
        // midpoint of the 0%→50% span → opacity 0.25.
        let css = "div { animation: fade 10s linear } \
                   @keyframes fade { 0% { opacity: 0 } 50% { opacity: 0.5 } 100% { opacity: 1 } }";
        let (d, t) = style_at("<div>x</div>", css, 2.5);
        assert!((t.computed(find(&d, "div")).opacity - 0.25).abs() < 1e-3);
    }

    #[test]
    fn animation_transform_midpoint() {
        // translate interpolates componentwise at the midpoint.
        let css = "div { animation: slide 10s linear } \
                   @keyframes slide { from { transform: translateX(0px) } \
                                      to { transform: translateX(100px) } }";
        let (d, t) = style_at("<div>x</div>", css, 5.0);
        match t.computed(find(&d, "div")).transform.as_slice() {
            [TransformFn::Translate(x, _)] => assert_eq!(*x, LengthPct::Px(50.0)),
            other => panic!("expected one Translate, got {other:?}"),
        }
    }

    // --- E59-M1: multiple animations ---

    #[test]
    fn anim_name_comma_list_two_animations() {
        // E59-M1: `animation-name: a, b` → two animations.
        let (d, t) = style("<div>x</div>", "div { animation-name: a, b }");
        let anims = &t.computed(find(&d, "div")).animation;
        assert_eq!(anims.len(), 2);
        assert_eq!(anims[0].name, "a");
        assert_eq!(anims[1].name, "b");
    }

    #[test]
    fn anim_shorthand_comma_list_durations() {
        // E59-M1: `animation: spin 1s, fade 2s linear` → two with right names/durations.
        let (d, t) = style(
            "<div>x</div>",
            "div { animation: spin 1s, fade 2s linear }",
        );
        let anims = &t.computed(find(&d, "div")).animation;
        assert_eq!(anims.len(), 2);
        assert_eq!(anims[0].name, "spin");
        assert!((anims[0].duration_s - 1.0).abs() < 1e-6);
        assert_eq!(anims[1].name, "fade");
        assert!((anims[1].duration_s - 2.0).abs() < 1e-6);
        assert_eq!(anims[1].timing, Easing::Linear);
    }

    #[test]
    fn anim_duration_cycles_over_names() {
        // E59-M1: two names, one duration → the duration cycles to both.
        let (d, t) = style(
            "<div>x</div>",
            "div { animation-name: a, b; animation-duration: 1s }",
        );
        let anims = &t.computed(find(&d, "div")).animation;
        assert_eq!(anims.len(), 2);
        assert!((anims[0].duration_s - 1.0).abs() < 1e-6);
        assert!((anims[1].duration_s - 1.0).abs() < 1e-6);
    }

    #[test]
    fn anim_sample_two_props_both_applied() {
        // E59-M1: one animation drives opacity, another drives color; at --at BOTH
        // are sampled.
        let css = "div { animation: fade 10s linear, recolor 10s linear } \
                   @keyframes fade { from { opacity: 0 } to { opacity: 1 } } \
                   @keyframes recolor { from { color: #000000 } to { color: #ffffff } }";
        let (d, t) = style_at("<div>x</div>", css, 5.0);
        let cs = t.computed(find(&d, "div"));
        assert!((cs.opacity - 0.5).abs() < 1e-3);
        assert_eq!((cs.color.r, cs.color.g, cs.color.b), (128, 128, 128));
    }

    #[test]
    fn anim_sample_same_prop_later_wins() {
        // E59-M1: two animations both drive opacity; the later one wins.
        let css = "div { animation: a 10s linear, b 10s linear } \
                   @keyframes a { from { opacity: 0 } to { opacity: 0.4 } } \
                   @keyframes b { from { opacity: 0 } to { opacity: 1 } }";
        let (d, t) = style_at("<div>x</div>", css, 10.0);
        // `a` would give 0.4, `b` gives 1.0; later (`b`) wins.
        assert_eq!(t.computed(find(&d, "div")).opacity, 1.0);
    }

    #[test]
    fn anim_single_byte_identical() {
        // E59-M1: a single animation is a Vec of length 1, sampled exactly as the
        // E17 Option path.
        let css = "div { animation: fade 10s linear } \
                   @keyframes fade { from { opacity: 0 } to { opacity: 1 } }";
        let (d, t) = style_at("<div>x</div>", css, 5.0);
        let cs = t.computed(find(&d, "div"));
        assert_eq!(cs.animation.len(), 1);
        assert!((cs.opacity - 0.5).abs() < 1e-3);
    }

    #[test]
    fn easing_linear_points_parses() {
        // E59-M2: `linear(0, 0.5 25%, 1)` → LinearPoints with the right points.
        let (d, t) = style(
            "<div>x</div>",
            "div { animation: a 1s linear(0, 0.5 25%, 1) }",
        );
        let anims = &t.computed(find(&d, "div")).animation;
        match &anims[0].timing {
            Easing::LinearPoints(pts) => {
                assert_eq!(pts.len(), 3);
                assert!((pts[0].0 - 0.0).abs() < 1e-6 && (pts[0].1 - 0.0).abs() < 1e-6);
                assert!((pts[1].0 - 0.25).abs() < 1e-6 && (pts[1].1 - 0.5).abs() < 1e-6);
                assert!((pts[2].0 - 1.0).abs() < 1e-6 && (pts[2].1 - 1.0).abs() < 1e-6);
            }
            other => panic!("expected LinearPoints, got {other:?}"),
        }
    }

    #[test]
    fn easing_steps_jump_keywords_parse() {
        // E59-M2: jump-both / jump-none / start alias.
        let (d, t) = style(
            "<div>x</div>",
            "div { animation-timing-function: steps(4, jump-both), steps(3, jump-none), steps(2, start) }",
        );
        let anims = &t.computed(find(&d, "div")).animation;
        assert_eq!(anims[0].timing, Easing::Steps(4, JumpTerm::Both));
        assert_eq!(anims[1].timing, Easing::Steps(3, JumpTerm::None));
        assert_eq!(anims[2].timing, Easing::Steps(2, JumpTerm::Start));
    }

    // --- E17-M3: transitions + broadened animatable properties ---

    #[test]
    fn transition_shorthand_parses() {
        let (d, t) = style("<div>x</div>", "div { transition: width 0.3s ease 0.1s }");
        let trs = &t.computed(find(&d, "div")).transitions;
        assert_eq!(trs.len(), 1);
        assert_eq!(trs[0].property, TransitionProp::Name("width".into()));
        assert!((trs[0].duration_s - 0.3).abs() < 1e-6);
        assert_eq!(trs[0].timing, Easing::CubicBezier(0.25, 0.1, 0.25, 1.0));
        assert!((trs[0].delay_s - 0.1).abs() < 1e-6);
    }

    #[test]
    fn transition_shorthand_comma_list() {
        let (d, t) = style(
            "<div>x</div>",
            "div { transition: width 1s, color 2s linear }",
        );
        let trs = &t.computed(find(&d, "div")).transitions;
        assert_eq!(trs.len(), 2);
        assert_eq!(trs[0].property, TransitionProp::Name("width".into()));
        assert!((trs[0].duration_s - 1.0).abs() < 1e-6);
        assert_eq!(trs[1].property, TransitionProp::Name("color".into()));
        assert_eq!(trs[1].timing, Easing::Linear);
    }

    #[test]
    fn transition_longhands_index_match() {
        // Two properties, one shared duration: the duration repeats to both.
        let (d, t) = style(
            "<div>x</div>",
            "div { transition-property: width, height; transition-duration: 2s }",
        );
        let trs = &t.computed(find(&d, "div")).transitions;
        assert_eq!(trs.len(), 2);
        assert_eq!(trs[0].property, TransitionProp::Name("width".into()));
        assert_eq!(trs[1].property, TransitionProp::Name("height".into()));
        assert!((trs[0].duration_s - 2.0).abs() < 1e-6);
        assert!((trs[1].duration_s - 2.0).abs() < 1e-6);
    }

    #[test]
    fn transition_property_all_and_none() {
        let (d, t) = style("<div>x</div>", "div { transition: all 1s }");
        assert_eq!(
            t.computed(find(&d, "div")).transitions[0].property,
            TransitionProp::All
        );
        let (d2, t2) = style(
            "<div>x</div>",
            "div { transition: width 1s; transition-property: none }",
        );
        let none = &t2.computed(find(&d2, "div")).transitions[0].property;
        assert_eq!(*none, TransitionProp::Name("none".into())); // E139-M2
    }

    #[test]
    fn keyframes_border_color_midpoint() {
        let css = "div { animation: bc 10s linear } \
                   @keyframes bc { from { border-color: #000000 } to { border-color: #ffffff } }";
        let (d, t) = style_at("<div>x</div>", css, 5.0);
        let c = t.computed(find(&d, "div")).border_color[0];
        assert_eq!((c.r, c.g, c.b), (128, 128, 128));
    }

    #[test]
    fn keyframes_border_radius_midpoint() {
        let css = "div { animation: r 10s linear } \
                   @keyframes r { from { border-radius: 0 } to { border-radius: 20px } }";
        let (d, t) = style_at("<div>x</div>", css, 5.0);
        assert_eq!(
            t.computed(find(&d, "div")).border_radius,
            [10.0, 10.0, 10.0, 10.0]
        );
    }

    #[test]
    fn keyframes_backdrop_filter_midpoint() {
        // E108-M6
        let css = "div { animation: s 4s linear -2s paused } \
                   @keyframes s { from { backdrop-filter: blur(20px) } to { backdrop-filter: none } }";
        let (d, t) = style_at("<div>x</div>", css, 0.0);
        assert_eq!(t.computed(find(&d, "div")).backdrop_filter, vec![FilterFn::Blur(10.0)]);
    }

    #[test]
    fn keyframes_box_shadow_midpoint() {
        let css = "div { animation: s 10s linear } \
                   @keyframes s { from { box-shadow: 0 0 0 #000000 } \
                                  to { box-shadow: 10px 20px 4px #000000 } }";
        let (d, t) = style_at("<div>x</div>", css, 5.0);
        let s = t.computed(find(&d, "div")).box_shadow[0];
        assert_eq!((s.offset_x, s.offset_y, s.blur), (5.0, 10.0, 2.0));
    }

    /// Style a page, mutate the styled tree's `to` value directly, then run the
    /// transition pass with a `from` cloned before the mutation.
    #[test]
    fn transition_samples_from_to_at_clock() {
        let css = "div { width: 100px; transition: width 10s linear }";
        let doc = parse("<div>x</div>");
        let sheet = parse_stylesheet(css);
        let vp = Viewport::from_width(800.0);
        let from_tree = style_tree_vp(&doc, std::slice::from_ref(&sheet), vp);
        // Build the `to` tree and bump width to 200px (as a script would).
        let mut to_tree = style_tree_vp(&doc, std::slice::from_ref(&sheet), vp);
        let id = find(&doc, "div");
        Rc::make_mut(to_tree.styles.get_mut(&id).unwrap()).width = Length::Px(200.0);

        // p=0 → from (100), p=0.5 → 150, p=1 → to (200).
        let mut t0 = clone_tree(&to_tree);
        apply_transitions(&doc, &from_tree, &mut t0, 0.0, vp);
        assert_eq!(t0.computed(id).width, Length::Px(100.0));

        let mut t5 = clone_tree(&to_tree);
        apply_transitions(&doc, &from_tree, &mut t5, 5.0, vp);
        assert_eq!(t5.computed(id).width, Length::Px(150.0));

        let mut t10 = clone_tree(&to_tree);
        apply_transitions(&doc, &from_tree, &mut t10, 10.0, vp);
        assert_eq!(t10.computed(id).width, Length::Px(200.0));

        // E116-M3: at its start a transition is running: `steps(2, start)`
        // has jumped half way.
        let css = "div { width: 100px; transition: width 10s steps(2, start) }";
        let sheet = parse_stylesheet(css);
        let from_tree = style_tree_vp(&doc, std::slice::from_ref(&sheet), vp);
        let mut to_tree = style_tree_vp(&doc, std::slice::from_ref(&sheet), vp);
        Rc::make_mut(to_tree.styles.get_mut(&id).unwrap()).width = Length::Px(200.0);
        apply_transitions(&doc, &from_tree, &mut to_tree, 0.0, vp);
        assert_eq!(to_tree.computed(id).width, Length::Px(150.0));
    }

    #[test]
    fn a_missing_end_keyframe_is_the_underlying_value() {
        // E116-M3: CSS Animations 1 §3.
        for (keyframes, at, opacity) in [
            ("to { opacity: 0 }", 5.0, 0.25),
            ("from { opacity: 0 }", 5.0, 0.25),
            ("50% { opacity: 0 }", 7.5, 0.25),
        ] {
            let css = format!(
                "div {{ opacity: 0.5; animation: a 10s linear }} @keyframes a {{ {keyframes} }}"
            );
            let (d, t) = style_at("<div>x</div>", &css, at);
            let got = t.computed(find(&d, "div")).opacity;
            assert!((got - opacity).abs() < 1e-3, "{keyframes} at {at}: {got}");
        }
    }

    // --- E59-M3: animations / transitions on ::before / ::after pseudos ---

    #[test]
    fn pseudo_before_animation_samples_opacity() {
        // A `::before` with an animation is sampled at `--at` just like an element.
        let css = "p::before { content: 'x'; animation: fade 1s linear } \
                   @keyframes fade { from { opacity: 1 } to { opacity: 0 } }";
        let before = |doc: &Document, t: &StyledTree| {
            t.pseudo(find(doc, "p"), PseudoElement::Before)
                .expect("::before entry")
                .0
                .opacity
        };
        // t=0 → 1 (the `from` frame).
        let (d0, t0) = style_at("<p>y</p>", css, 0.0);
        assert_eq!(before(&d0, &t0), 1.0);
        // t=0.5 → 0.5 (linear midpoint).
        let (d5, t5) = style_at("<p>y</p>", css, 0.5);
        assert!((before(&d5, &t5) - 0.5).abs() < 1e-3, "{}", before(&d5, &t5));
    }

    #[test]
    fn pseudo_after_animation_samples_opacity() {
        // `::after` (resolved after the subtree) is sampled identically.
        let css = "p::after { content: 'x'; animation: fade 1s linear } \
                   @keyframes fade { from { opacity: 1 } to { opacity: 0 } }";
        let (d, t) = style_at("<p>y</p>", css, 0.5);
        let op = t
            .pseudo(find(&d, "p"), PseudoElement::After)
            .expect("::after entry")
            .0
            .opacity;
        assert!((op - 0.5).abs() < 1e-3, "{op}");
    }

    #[test]
    fn pseudo_no_animation_untouched() {
        // A `::before` without an animation keeps its cascaded opacity (1.0), even
        // when an unrelated `@keyframes` exists in the sheet.
        let css = "p::before { content: 'x' } \
                   @keyframes fade { from { opacity: 1 } to { opacity: 0 } }";
        let (d, t) = style_at("<p>y</p>", css, 0.5);
        let op = t
            .pseudo(find(&d, "p"), PseudoElement::Before)
            .expect("::before entry")
            .0
            .opacity;
        assert_eq!(op, 1.0);
    }

    #[test]
    fn pseudo_before_transition_samples_from_to() {
        // A `::before` transition interpolates from the pre-script pseudo style to
        // the current one. Build `from`/`to` trees and bump the ::before opacity.
        let css = "p::before { content: 'x'; opacity: 1; transition: opacity 10s linear }";
        let doc = parse("<p>y</p>");
        let sheet = parse_stylesheet(css);
        let vp = Viewport::from_width(800.0);
        let from_tree = style_tree_vp(&doc, std::slice::from_ref(&sheet), vp);
        let id = find(&doc, "p");

        let build_to = || {
            let mut tree = style_tree_vp(&doc, std::slice::from_ref(&sheet), vp);
            // Script lowers the ::before opacity to 0.
            tree.before.get_mut(&id).unwrap().0.opacity = 0.0;
            tree
        };
        let op = |t: &StyledTree| t.pseudo(id, PseudoElement::Before).unwrap().0.opacity;

        // p=0 → from (1.0).
        let mut t0 = build_to();
        apply_transitions(&doc, &from_tree, &mut t0, 0.0, vp);
        assert_eq!(op(&t0), 1.0);
        // p=0.5 → 0.5.
        let mut t5 = build_to();
        apply_transitions(&doc, &from_tree, &mut t5, 5.0, vp);
        assert!((op(&t5) - 0.5).abs() < 1e-3, "{}", op(&t5));
        // p=1 → to (0.0).
        let mut t10 = build_to();
        apply_transitions(&doc, &from_tree, &mut t10, 10.0, vp);
        assert_eq!(op(&t10), 0.0);
    }

    /// Helper: deep-clone a StyledTree for repeated sampling.
    fn clone_tree(src: &StyledTree) -> StyledTree {
        let mut out = StyledTree::default();
        for (k, v) in &src.styles {
            out.styles.insert(*k, v.clone());
        }
        out
    }

    // --- E21-M1: CSS filter ---

    use computed::FilterFn;

    fn filt(html: &str, css: &str, tag: &str) -> Vec<FilterFn> {
        let (doc, t) = style(html, css);
        t.computed(find(&doc, tag)).filter.clone()
    }

    #[test]
    fn filter_none_is_empty() {
        assert!(filt("<div>x</div>", "div { filter: none }", "div").is_empty());
    }

    #[test]
    fn filter_blur_px() {
        assert_eq!(
            filt("<div>x</div>", "div { filter: blur(4px) }", "div"),
            vec![FilterFn::Blur(4.0)]
        );
    }

    #[test]
    fn filter_grayscale_percent() {
        assert_eq!(
            filt("<div>x</div>", "div { filter: grayscale(50%) }", "div"),
            vec![FilterFn::Grayscale(0.5)]
        );
    }

    #[test]
    fn filter_brightness_number() {
        assert_eq!(
            filt("<div>x</div>", "div { filter: brightness(1.2) }", "div"),
            vec![FilterFn::Brightness(1.2)]
        );
    }

    #[test]
    fn filter_hue_rotate_deg() {
        let f = filt("<div>x</div>", "div { filter: hue-rotate(90deg) }", "div");
        match f.as_slice() {
            [FilterFn::HueRotate(rad)] => {
                assert!((rad - std::f32::consts::FRAC_PI_2).abs() < 1e-4, "{rad}");
            }
            _ => panic!("expected one HueRotate: {f:?}"),
        }
    }

    #[test]
    fn filter_drop_shadow() {
        let f = filt(
            "<div>x</div>",
            "div { filter: drop-shadow(2px 2px 3px red) }",
            "div",
        );
        assert_eq!(
            f,
            vec![FilterFn::DropShadow {
                dx: 2.0,
                dy: 2.0,
                blur: 3.0,
                color: Rgba {
                    r: 255,
                    g: 0,
                    b: 0,
                    a: 255
                },
            }]
        );
    }

    #[test]
    fn filter_chain_of_two() {
        assert_eq!(
            filt(
                "<div>x</div>",
                "div { filter: grayscale(1) brightness(0.5) }",
                "div"
            ),
            vec![FilterFn::Grayscale(1.0), FilterFn::Brightness(0.5)]
        );
    }

    #[test]
    fn filter_not_inherited() {
        let f = filt(
            "<div><span>x</span></div>",
            "div { filter: blur(4px) }",
            "span",
        );
        assert!(f.is_empty(), "filter must not inherit: {f:?}");
    }

    // --- E21-M2: blend modes ---

    use computed::BlendMode;

    #[test]
    fn mix_blend_mode_multiply() {
        let (doc, t) = style("<div>x</div>", "div { mix-blend-mode: multiply }");
        assert_eq!(
            t.computed(find(&doc, "div")).mix_blend_mode,
            BlendMode::Multiply
        );
    }

    #[test]
    fn mix_blend_mode_initial_normal() {
        let (doc, t) = style("<div>x</div>", "div {}");
        assert_eq!(
            t.computed(find(&doc, "div")).mix_blend_mode,
            BlendMode::Normal
        );
    }

    #[test]
    fn background_blend_mode_list() {
        let (doc, t) = style(
            "<div>x</div>",
            "div { background-blend-mode: multiply, screen }",
        );
        assert_eq!(
            t.computed(find(&doc, "div")).background_blend_mode,
            vec![BlendMode::Multiply, BlendMode::Screen]
        );
    }

    #[test]
    fn mix_blend_mode_not_inherited() {
        let (doc, t) = style(
            "<div><span>x</span></div>",
            "div { mix-blend-mode: multiply }",
        );
        assert_eq!(
            t.computed(find(&doc, "span")).mix_blend_mode,
            BlendMode::Normal
        );
    }

    #[test]
    fn background_blend_mode_not_inherited() {
        let (doc, t) = style(
            "<div><span>x</span></div>",
            "div { background-blend-mode: multiply }",
        );
        assert!(t
            .computed(find(&doc, "span"))
            .background_blend_mode
            .is_empty());
    }

    // --- E32-M3: isolation ---

    use computed::Isolation;

    #[test]
    fn isolation_isolate() {
        let (doc, t) = style("<div>x</div>", "div { isolation: isolate }");
        assert_eq!(t.computed(find(&doc, "div")).isolation, Isolation::Isolate);
    }

    #[test]
    fn isolation_auto() {
        let (doc, t) = style("<div>x</div>", "div { isolation: auto }");
        assert_eq!(t.computed(find(&doc, "div")).isolation, Isolation::Auto);
    }

    #[test]
    fn isolation_initial_auto() {
        let (doc, t) = style("<div>x</div>", "div {}");
        assert_eq!(t.computed(find(&doc, "div")).isolation, Isolation::Auto);
    }

    // --- E21-M3: mask-image + backdrop-filter ---

    use computed::{BgGeometryBox, BgImage, BgRepeat, MaskMode};

    #[test]
    fn mask_image_gradient_parses() {
        let (doc, t) = style(
            "<div>x</div>",
            "div { mask-image: linear-gradient(black, rgba(0,0,0,0)) }",
        );
        let mask = t.computed(find(&doc, "div")).mask.clone();
        assert_eq!(mask.len(), 1);
        let m = &mask[0];
        assert!(matches!(m.layer.image, BgImage::Gradient(_)));
        assert_eq!(m.mode, MaskMode::Alpha); // initial
    }

    #[test]
    fn mask_mode_luminance_parses() {
        let (doc, t) = style(
            "<div>x</div>",
            "div { mask-image: linear-gradient(black, white); mask-mode: luminance }",
        );
        let mask = t.computed(find(&doc, "div")).mask.clone();
        assert_eq!(mask[0].mode, MaskMode::Luminance);
    }

    #[test]
    fn mask_origin_clip_default_border_box() {
        let (doc, t) = style(
            "<div>x</div>",
            "div { mask-image: linear-gradient(black, white) }",
        );
        let mask = t.computed(find(&doc, "div")).mask.clone();
        assert_eq!(mask[0].layer.origin, BgGeometryBox::BorderBox); // initial
        assert_eq!(mask[0].layer.clip, BgGeometryBox::BorderBox); // initial
    }

    #[test]
    fn mask_origin_clip_parses() {
        let (doc, t) = style(
            "<div>x</div>",
            "div { mask-image: linear-gradient(black, white); \
             mask-origin: content-box; mask-clip: padding-box }",
        );
        let mask = t.computed(find(&doc, "div")).mask.clone();
        assert_eq!(mask[0].layer.origin, BgGeometryBox::ContentBox);
        assert_eq!(mask[0].layer.clip, BgGeometryBox::PaddingBox);
    }

    #[test]
    fn mask_none_clears() {
        let (doc, t) = style("<div>x</div>", "div { mask-image: none }");
        assert!(t.computed(find(&doc, "div")).mask.is_empty());
    }

    #[test]
    fn mask_not_inherited() {
        let (doc, t) = style(
            "<div><span>x</span></div>",
            "div { mask-image: linear-gradient(black, rgba(0,0,0,0)) }",
        );
        assert!(t.computed(find(&doc, "span")).mask.is_empty());
    }

    // --- E47-M3: multi-layer masks + `mask` shorthand ---

    #[test]
    fn mask_image_comma_list_two_layers() {
        let (doc, t) = style(
            "<div>x</div>",
            "div { mask-image: linear-gradient(black, white), url(x.png) }",
        );
        let mask = t.computed(find(&doc, "div")).mask.clone();
        assert_eq!(mask.len(), 2, "two comma-separated layers");
        assert!(matches!(mask[0].layer.image, BgImage::Gradient(_)));
        assert!(matches!(mask[1].layer.image, BgImage::Url(_)));
    }

    #[test]
    fn mask_position_applies_per_layer() {
        let (doc, t) = style(
            "<div>x</div>",
            "div { mask-image: url(a.png), url(b.png); mask-position: 0% 0%, 10px 20px }",
        );
        let mask = t.computed(find(&doc, "div")).mask.clone();
        assert_eq!(mask.len(), 2);
        assert_eq!(
            mask[0].layer.position,
            (LengthPct::Percent(0.0), LengthPct::Percent(0.0))
        );
        assert_eq!(mask[1].layer.position, (LengthPct::Px(10.0), LengthPct::Px(20.0)));
    }

    #[test]
    fn mask_size_repeat_cycle_per_layer() {
        // One repeat value cycles across both layers.
        let (doc, t) = style(
            "<div>x</div>",
            "div { mask-image: url(a.png), url(b.png); mask-repeat: no-repeat }",
        );
        let mask = t.computed(find(&doc, "div")).mask.clone();
        assert_eq!(mask.len(), 2);
        assert_eq!(mask[0].layer.repeat, BgRepeat::NoRepeat);
        assert_eq!(mask[1].layer.repeat, BgRepeat::NoRepeat); // cycled
    }

    #[test]
    fn mask_shorthand_image_and_position() {
        let (doc, t) = style("<div>x</div>", "div { mask: url(a.png) 10px 20px }");
        let mask = t.computed(find(&doc, "div")).mask.clone();
        assert_eq!(mask.len(), 1);
        assert!(matches!(mask[0].layer.image, BgImage::Url(_)));
        assert_eq!(mask[0].layer.position, (LengthPct::Px(10.0), LengthPct::Px(20.0)));
    }

    #[test]
    fn mask_shorthand_position_and_size() {
        let (doc, t) = style(
            "<div>x</div>",
            "div { mask: url(a.png) 10px 20px / 50px 60px }",
        );
        let mask = t.computed(find(&doc, "div")).mask.clone();
        assert_eq!(mask.len(), 1);
        assert_eq!(mask[0].layer.position, (LengthPct::Px(10.0), LengthPct::Px(20.0)));
        assert_eq!(
            mask[0].layer.size,
            computed::BgSize::Explicit(
                computed::BgSizeAxis::Length(LengthPct::Px(50.0)),
                computed::BgSizeAxis::Length(LengthPct::Px(60.0))
            )
        );
    }

    #[test]
    fn mask_shorthand_two_layers_with_repeat() {
        let (doc, t) = style(
            "<div>x</div>",
            "div { mask: linear-gradient(black, white) no-repeat, url(b.png) }",
        );
        let mask = t.computed(find(&doc, "div")).mask.clone();
        assert_eq!(mask.len(), 2);
        assert!(matches!(mask[0].layer.image, BgImage::Gradient(_)));
        assert_eq!(mask[0].layer.repeat, BgRepeat::NoRepeat);
        assert!(matches!(mask[1].layer.image, BgImage::Url(_)));
        assert_eq!(mask[1].layer.repeat, BgRepeat::Repeat); // default
    }

    #[test]
    fn webkit_mask_shorthand_alias() {
        let (doc, t) = style("<div>x</div>", "div { -webkit-mask: url(a.png) }");
        let mask = t.computed(find(&doc, "div")).mask.clone();
        assert_eq!(mask.len(), 1);
        assert!(matches!(mask[0].layer.image, BgImage::Url(_)));
    }

    #[test]
    fn backdrop_filter_parses() {
        let (doc, t) = style("<div>x</div>", "div { backdrop-filter: blur(3px) }");
        assert_eq!(
            t.computed(find(&doc, "div")).backdrop_filter,
            vec![FilterFn::Blur(3.0)]
        );
    }

    #[test]
    fn backdrop_filter_not_inherited() {
        let (doc, t) = style(
            "<div><span>x</span></div>",
            "div { backdrop-filter: blur(3px) }",
        );
        assert!(t.computed(find(&doc, "span")).backdrop_filter.is_empty());
    }

    // E136-M7: an author rule without a color leaves the placeholder grey.
    #[test]
    fn placeholder_is_grey_until_colored() {
        let doc = parse("<input id=a placeholder=x><textarea id=b placeholder=x></textarea>");
        let css = "::placeholder { font-style: italic } #b::placeholder { color: red }";
        let t = style_tree(&doc, &[parse_stylesheet(css)]);
        let pseudo = |id| t.pseudo_style(find_id(&doc, id), PseudoElement::Placeholder).unwrap();
        let color = |id| pseudo(id).color;
        assert_eq!(color("a"), Rgba { r: 0x75, g: 0x75, b: 0x75, a: 255 });
        assert_eq!(color("b"), red());
    }

    // --- E33-M3: Shadow DOM style encapsulation + :host / ::slotted ---

    fn orange() -> Rgba {
        Rgba {
            r: 255,
            g: 165,
            b: 0,
            a: 255,
        }
    }

    /// Build a document with one host `<div id=host>` (a light `<p>` is inside as
    /// a slotted child), attach an open shadow root, and populate the shadow tree
    /// via the callback (given the doc + shadow root id). Returns the styled tree.
    fn shadow_doc(
        doc_author_css: &str,
        light: &str,
        build_shadow: impl FnOnce(&mut Document, NodeId),
    ) -> (Document, StyledTree) {
        let mut doc = parse(&format!("<div id=host>{light}</div>"));
        let host = find_id(&doc, "host");
        let sr = doc.attach_shadow(host, starfish_dom::ShadowMode::Open);
        build_shadow(&mut doc, sr);
        let sheet = parse_stylesheet(doc_author_css);
        let tree = style_tree(&doc, &[sheet]);
        (doc, tree)
    }

    /// Append a `<style>` (with the given CSS as a text child) to `parent`.
    fn append_style(doc: &mut Document, parent: NodeId, css: &str) {
        let st = doc.create_element("style");
        let txt = doc.create_text(css);
        doc.append_child(st, txt);
        doc.append_child(parent, st);
    }

    #[test]
    fn shadow_style_is_encapsulated() {
        // Document rule colors <p> blue; the shadow scope colors its own <p> red.
        // Neither leaks across the boundary. The light <p> lives outside the host
        // so it is always part of the (light) render.
        let mut doc = parse("<div id=host></div><p id=light>light</p>");
        let host = find_id(&doc, "host");
        let sr = doc.attach_shadow(host, starfish_dom::ShadowMode::Open);
        append_style(&mut doc, sr, "p { color: red }");
        let p = doc.create_element("p");
        let txt = doc.create_text("shadow");
        doc.append_child(p, txt);
        doc.append_child(sr, p);
        let t = style_tree(&doc, &[parse_stylesheet("p { color: blue }")]);

        let shadow_p = doc
            .children(sr)
            .into_iter()
            .find(|n| doc.tag_name(*n) == Some("p"))
            .unwrap();
        let light_p = find_id(&doc, "light");
        assert_eq!(
            t.computed(shadow_p).color,
            red(),
            "shadow <p> uses shadow rule, NOT the document rule"
        );
        assert_eq!(
            t.computed(light_p).color,
            blue(),
            "light <p> uses document rule, NOT the shadow rule"
        );
    }

    #[test]
    fn host_selector_styles_host() {
        let (doc, t) = shadow_doc("", "x", |doc, sr| {
            append_style(doc, sr, ":host { background-color: green }");
        });
        let host = find_id(&doc, "host");
        assert_eq!(t.computed(host).background_color, green());
    }

    #[test]
    fn host_functional_matches_class() {
        // :host(.on) only applies when the host has class `on`.
        let (doc_on, t_on) = {
            let mut doc = parse("<div id=host class=on>x</div>");
            let host = find_id(&doc, "host");
            let sr = doc.attach_shadow(host, starfish_dom::ShadowMode::Open);
            append_style(&mut doc, sr, ":host(.on) { background-color: green }");
            let tree = style_tree(&doc, &[parse_stylesheet("")]);
            (doc, tree)
        };
        assert_eq!(
            t_on.computed(find_id(&doc_on, "host")).background_color,
            green()
        );

        let (doc_off, t_off) = shadow_doc("", "x", |doc, sr| {
            append_style(doc, sr, ":host(.on) { background-color: green }");
        });
        // Host has no class `on` → :host(.on) does not match → initial bg.
        assert_eq!(
            t_off.computed(find_id(&doc_off, "host")).background_color,
            ComputedStyle::initial().background_color
        );
    }

    #[test]
    fn slotted_styles_distributed_child() {
        // ::slotted(span) colors a slotted light <span>, but NOT a shadow <span>.
        let (doc, t) = shadow_doc("", "<span>light</span>", |doc, sr| {
            append_style(doc, sr, "::slotted(span) { color: #ffa500 }");
            let slot = doc.create_element("slot");
            doc.append_child(sr, slot);
            // A non-slotted shadow span (should NOT be colored by ::slotted).
            let shadow_span = doc.create_element("span");
            doc.append_child(sr, shadow_span);
        });
        let light_span = find(&doc, "span"); // first <span> = light, distributed.
        let sr = doc.shadow_root(find_id(&doc, "host")).unwrap();
        let shadow_span = doc
            .children(sr)
            .into_iter()
            .find(|n| doc.tag_name(*n) == Some("span"))
            .unwrap();
        assert_eq!(
            t.computed(light_span).color,
            orange(),
            "slotted light span colored"
        );
        assert_eq!(
            t.computed(shadow_span).color,
            ComputedStyle::initial().color,
            "non-slotted shadow span not colored by ::slotted"
        );
    }

    #[test]
    fn host_is_featureless_and_context_orders_the_cascade() {
        let doc_css = "span::before { content: 'x' } span { width: 1px } \
                       span { height: 1px !important }";
        let (doc, t) = shadow_doc(doc_css, "<span class=in>light</span>", |doc, sr| {
            append_style(
                doc,
                sr,
                "::slotted(.in)::before { content: 'y'; color: #ffa500 } \
                 i ::slotted(span) { color: red } \
                 b::slotted(*) { color: red } \
                 #s::slotted(span) { width: 2px; height: 2px !important } \
                 :host p { color: red } :host > :not(b) { width: 3px } \
                 body p, #host p, div:host p, :host:not(.x) p, :not(b) p { color: #ffa500 } \
                 :host::after { content: 'z' } :host .q, :host:has(#none) { width: 9px } \
                 @media print { :host { width: 9px } }",
            );
            let slot = doc.create_element("slot");
            doc.set_attribute(slot, "id", "s");
            doc.append_child(sr, slot);
            let p = doc.create_element("p");
            doc.append_child(sr, p);
        });
        let (host, span) = (find_id(&doc, "host"), find(&doc, "span"));
        let p = *doc.children(doc.shadow_root(host).unwrap()).last().unwrap();
        // Only `:host` sees the host, from anywhere in its tree.
        assert_eq!(t.computed(p).color, red());
        assert_eq!(t.computed(p).width, Length::Px(3.0));
        assert_eq!(t.computed(host).width, Length::Auto);
        assert_eq!(t.pseudo(host, PseudoElement::After).unwrap().1, "z");
        // The outer tree wins, among important declarations the inner one.
        let s = t.computed(span);
        assert_eq!((&s.width, &s.height), (&Length::Px(1.0), &Length::Px(2.0)));
        assert_eq!(s.color, ComputedStyle::initial().color);
        let before = t.pseudo(span, PseudoElement::Before).unwrap();
        assert_eq!((before.1.as_str(), before.0.color), ("x", orange()));
    }
}

#[cfg(test)]
mod e89_tests {
    use super::*;
    use starfish_css::parse_stylesheet;
    use starfish_html::parse;

    fn style(html: &str, css: &str) -> (Document, StyledTree) {
        let doc = parse(html);
        let tree = style_tree(&doc, &[parse_stylesheet(css)]);
        (doc, tree)
    }

    /// Every element matching `pick`, in document order.
    fn all(doc: &Document, pick: impl Fn(NodeId) -> bool) -> Vec<NodeId> {
        let mut out = Vec::new();
        let mut stack = vec![doc.root()];
        while let Some(n) = stack.pop() {
            if pick(n) {
                out.push(n);
            }
            stack.extend(doc.children(n).into_iter().rev());
        }
        out
    }

    fn id(doc: &Document, id: &str) -> NodeId {
        all(doc, |n| doc.get_attribute(n, "id") == Some(id))[0]
    }

    fn rgb(r: u8, g: u8, b: u8) -> Rgba {
        Rgba { r, g, b, a: 255 }
    }

    /// E89-M5: Hacker-News-like markup gets its presentational hints.
    #[test]
    fn hn_presentational_hints() {
        let html = "<body text=#333333><table id=main bgcolor=#f6f6ef width=85% border=0 \
                    cellpadding=4 cellspacing=0 align=center>\
                    <tr><td id=bar bgcolor=ff6600 height=10>x</td></tr>\
                    <tr valign=bottom><td id=rank align=right valign=top nowrap width=200>1.</td>\
                    <td id=row>y</td></tr></table>\
                    <font id=f color=#828282 face='Verdana, Geneva' size=+1>z</font>\
                    <table id=b border cellspacing=3 align=right><tr><th id=c align=middle>w</th></tr></table>";
        let (doc, t) = style(html, "");
        let s = |i| t.computed(id(&doc, i));
        assert_eq!(s("main").background_color, rgb(0xf6, 0xf6, 0xef));
        assert_eq!(s("main").width, Length::Percent(85.0));
        assert_eq!(s("main").margin_left, Length::Auto);
        assert_eq!(s("main").margin_right, Length::Auto);
        assert_eq!(s("main").border_spacing, (0.0, 0.0));
        assert_eq!(s("main").border_top_width, 0.0, "border=0 draws none");
        assert_eq!(s("bar").background_color, rgb(0xff, 0x66, 0x00));
        assert_eq!(s("bar").height, Length::Px(10.0));
        assert_eq!(s("bar").padding_left, Length::Px(4.0), "table cellpadding");
        assert_eq!(s("rank").text_align, TextAlign::Right);
        assert_eq!(s("rank").vertical_align, VerticalAlign::Top);
        assert_eq!(s("rank").white_space, WhiteSpace::Nowrap);
        assert_eq!(s("rank").width, Length::Px(200.0));
        // A row's valign reaches its cells (`td { vertical-align: inherit }`).
        assert_eq!(s("row").vertical_align, VerticalAlign::Bottom);
        assert_eq!(s("row").padding_top, Length::Px(4.0));
        let body = all(&doc, |n| doc.tag_name(n) == Some("body"))[0];
        assert_eq!(t.computed(body).color, rgb(0x33, 0x33, 0x33));
        assert_eq!(s("f").color, rgb(0x82, 0x82, 0x82));
        assert_eq!(s("f").font_family, ["Verdana", "Geneva"]);
        assert_eq!(s("f").font_size, 18.0, "size=+1 → large");
        // `<table border>`: the table 1px outset, its cells 1px inset.
        assert_eq!(s("b").border_top_width, 1.0);
        assert_eq!(s("b").border_spacing, (3.0, 3.0));
        assert_eq!(s("b").float, Float::Right);
        assert_eq!(s("c").border_left_width, 1.0);
        assert_eq!(s("c").padding_left, Length::Px(1.0));
        assert_eq!(s("c").text_align, TextAlign::Center);
    }

    /// E130-M1: `marginwidth` / `marginheight`, then the side attributes,
    /// then the `<iframe>`'s.
    #[test]
    fn body_margin_attributes_and_the_frames() {
        let body = |html: &str, frame: &str| {
            let mut doc = parse(html);
            let container = parse(frame);
            let el = all(&container, |n| container.tag_name(n) == Some("iframe"))[0];
            doc.set_frame_margins(&container, el);
            let t = style_tree(&doc, &[]);
            let b = all(&doc, |n| doc.tag_name(n) == Some("body"))[0];
            let s = t.computed(b);
            [&s.margin_top, &s.margin_right, &s.margin_bottom, &s.margin_left].map(Clone::clone)
        };
        let px = Length::Px;
        let frame = "<iframe marginwidth=20 marginheight=30></iframe>";
        let r = body("<body marginwidth=100 topmargin=5 bottommargin=x>", frame);
        // An attribute that is present wins even when it does not parse.
        assert_eq!(r, [px(5.0), px(100.0), px(8.0), px(100.0)]);
        assert_eq!(body("<body leftmargin=40>", frame), [px(30.0), px(20.0), px(30.0), px(40.0)]);
        assert_eq!(body("<body>", "<iframe></iframe>"), [px(8.0), px(8.0), px(8.0), px(8.0)]);
    }

    /// Any author rule — even `*`, or one in a layer — and inline style beat a
    /// hint.
    #[test]
    fn author_rule_overrides_hint() {
        let html = "<table cellpadding=4><tr>\
                    <td id=a bgcolor=red align=right>x</td>\
                    <td id=b style='text-align:center' align=right>y</td></tr></table>";
        let (doc, t) = style(html, "* { background-color: #0000ff } td { padding: 1px }");
        let a = t.computed(id(&doc, "a"));
        assert_eq!(a.background_color, rgb(0, 0, 0xff));
        assert_eq!(a.padding_left, Length::Px(1.0));
        assert_eq!(
            a.text_align,
            TextAlign::Right,
            "no rule sets it: the hint stays"
        );
        assert_eq!(t.computed(id(&doc, "b")).text_align, TextAlign::Center);
        let (doc, t) = style(html, "@layer x { td { text-align: left } }");
        assert_eq!(t.computed(id(&doc, "a")).text_align, TextAlign::Left);
    }

    /// Hints are built per element, outside the match cache: cells differing
    /// only in `bgcolor` (or in their table's `cellpadding`) keep their own
    /// values while the cache stays on.
    #[test]
    fn hints_do_not_alias_in_the_cascade_cache() {
        let mut html = String::new();
        for i in 0..50 {
            let p = i % 2 * 5;
            html.push_str(&format!(
                "<table cellpadding={p}><tr><td class=x bgcolor=#{i:02x}0000>x</td></tr></table>"
            ));
        }
        cascade::CASCADE_MATCH_CALLS.with(|c| c.set(0));
        let (doc, t) = style(&html, "td.x { color: red }");
        let calls = cascade::CASCADE_MATCH_CALLS.with(|c| c.get());
        assert!(calls < 20, "expected cache on (<20 calls), got {calls}");
        let tds = all(&doc, |n| doc.tag_name(n) == Some("td"));
        assert_eq!(tds.len(), 50);
        for (i, td) in tds.into_iter().enumerate() {
            let s = t.computed(td);
            assert_eq!(s.background_color, rgb(i as u8, 0, 0));
            assert_eq!(s.padding_left, Length::Px((i % 2 * 5) as f32));
        }
    }

    /// E89-M5: Sibling elements with different presentational attributes and
    /// cells inside tables with different `border`/`cellpadding` (including
    /// nested tables) do not alias in the cascade cache while the cache stays on.
    #[test]
    fn sibling_hints_and_table_border_do_not_alias_in_cache() {
        let html = "<div class=box align=left>a</div>\
                    <div class=box align=right>b</div>\
                    <div class=box align=center>c</div>\
                    <font class=fn size=1 color=#ff0000>1</font>\
                    <font class=fn size=7 color=#00ff00>7</font>\
                    <table border=2 cellpadding=6><tr>\
                      <td id=outer class=c>o</td>\
                      <td><table border=0 cellpadding=1><tr>\
                        <td id=inner class=c>i</td>\
                      </tr></table></td>\
                    </tr></table>\
                    <table border=0><tr><td id=plain class=c>p</td></tr></table>";
        cascade::CASCADE_MATCH_CALLS.with(|c| c.set(0));
        let (doc, t) = style(html, ".box { color: black } .c { color: navy }");
        let calls = cascade::CASCADE_MATCH_CALLS.with(|c| c.get());
        // Cache stays ON: repeated tags/classes share selector match results.
        assert!(calls < 15, "expected cache on (<15 calls), got {calls}");

        let divs = all(&doc, |n| doc.tag_name(n) == Some("div"));
        assert_eq!(t.computed(divs[0]).text_align, TextAlign::Left);
        assert_eq!(t.computed(divs[1]).text_align, TextAlign::Right);
        assert_eq!(t.computed(divs[2]).text_align, TextAlign::Center);

        let fonts = all(&doc, |n| doc.tag_name(n) == Some("font"));
        assert_eq!(t.computed(fonts[0]).font_size, 10.0);
        assert_eq!(t.computed(fonts[0]).color, rgb(0xff, 0, 0));
        assert_eq!(t.computed(fonts[1]).font_size, 48.0);
        assert_eq!(t.computed(fonts[1]).color, rgb(0, 0xff, 0));

        // Outer cell inherits outer table's border=2 (→ 1px) and cellpadding=6.
        let outer = t.computed(id(&doc, "outer"));
        assert_eq!(outer.border_top_width, 1.0);
        assert_eq!(outer.padding_left, Length::Px(6.0));
        // Inner cell uses its nearest table (border=0, cellpadding=1), not outer.
        let inner = t.computed(id(&doc, "inner"));
        assert_eq!(inner.border_top_width, 0.0);
        assert_eq!(inner.padding_left, Length::Px(1.0));
        // Plain table (border=0, no cellpadding) gets neither: the default 1px.
        let plain = t.computed(id(&doc, "plain"));
        assert_eq!(plain.border_top_width, 0.0);
        assert_eq!(plain.padding_left, Length::Px(1.0));
    }

    /// E89-M5: Additional element-specific hints (`hr`/`col` width,
    /// `p`/`h1`/`caption` align, `table align=left`, `@layer *` override).
    #[test]
    fn extra_element_hints_and_layer_star_override() {
        let html = "<hr id=hr width=50%>\
                    <table id=t align=left><colgroup><col id=col width=120></colgroup>\
                    <caption id=cap align=right>c</caption></table>\
                    <p id=p align=justify>p</p>\
                    <h1 id=h align=center>h</h1>";
        let (doc, t) = style(html, "");
        let s = |i| t.computed(id(&doc, i));
        assert_eq!(s("hr").width, Length::Percent(50.0));
        assert_eq!(s("t").float, Float::Left);
        assert_eq!(s("col").width, Length::Px(120.0));
        assert_eq!(s("cap").text_align, TextAlign::Right);
        assert_eq!(s("p").text_align, TextAlign::Justify);
        assert_eq!(s("h").text_align, TextAlign::Center);

        // Even a zero-specificity `*` rule in the first `@layer` beats a hint.
        let (doc, t) = style(
            "<p id=p align=right>x</p>",
            "@layer base { * { text-align: left } }",
        );
        assert_eq!(t.computed(id(&doc, "p")).text_align, TextAlign::Left);
    }
}

#[cfg(test)]
mod e90_tests {
    use super::*;
    use starfish_html::parse;

    /// E90-M5: in quirks mode (no doctype) a table does not inherit text
    /// alignment or font (HTML §15.3.7); with `<!DOCTYPE html>` it does.
    #[test]
    fn quirks_tables_do_not_inherit_text_align_or_font() {
        let html = "<center style='font-size: 20px; white-space: nowrap'>\
                    <table><tr><td>x</td></tr></table></center>";
        let cell = |doc: &Document, t: &StyledTree| {
            let mut stack = vec![doc.root()];
            while let Some(n) = stack.pop() {
                if doc.tag_name(n) == Some("td") {
                    let s = t.computed(n);
                    return (s.text_align, s.font_size, s.white_space);
                }
                stack.extend(doc.children(n));
            }
            unreachable!("no td")
        };
        let init = ComputedStyle::initial();
        let doc = parse(html);
        let t = style_tree(&doc, &[]);
        assert_eq!(
            cell(&doc, &t),
            (init.text_align, init.font_size, init.white_space)
        );
        let doc = parse(&format!("<!DOCTYPE html>{html}"));
        let t = style_tree(&doc, &[]);
        assert_eq!(
            cell(&doc, &t),
            (TextAlign::Center, 20.0, WhiteSpace::Nowrap)
        );
    }
}

#[cfg(test)]
mod e95_tests {
    use super::*;
    use starfish_css::parse_stylesheet;

    const HTML: &str = "<html><body>\
        <div class='a' id='a1'><p class='b'>x<span class='c'>y</span></p>\
          <div class='c'><span class='b'>z</span><i>w</i></div></div>\
        <p class='b' id='s1'>n</p><p class='d'>m<span>k</span></p>\
        <div class='e'><a href='#' id='l'>l</a><input id='f'></div>\
        <ul><li>one</li><li class='a'>two</li></ul></body></html>";

    // `:hover` subject, descendant, child (with inherited / `em` values),
    // sibling, `::before` / `::after`, `:not()`, `:is()` and the other states.
    const CSS: &str = ".a:hover { color: red }
        .a:hover .b { background-color: blue }
        .a:hover > .c { font-size: 30px; margin-left: 1em }
        .a:hover + .b { color: green }
        .a:hover ~ .d { border-top: 2px solid red }
        .a:hover::before { content: 'x'; color: purple }
        .b:hover::after { content: 'y' }
        :not(:hover) > .e { margin-left: 3px }
        .e:focus-within a { padding: 1px }
        input:focus { outline: 1px solid red }
        span:active { color: orange }
        p:target { color: pink }
        :is(li:hover) { font-weight: bold }";

    fn elements(doc: &Document) -> Vec<NodeId> {
        (0..doc.node_count())
            .map(NodeId::from_index)
            .filter(|&n| doc.tag_name(n).is_some())
            .collect()
    }

    fn by_id(doc: &Document, id: &str) -> Option<NodeId> {
        elements(doc)
            .into_iter()
            .find(|&n| doc.get_attribute(n, "id") == Some(id))
    }

    fn hovers(doc: &Document) -> Vec<Interaction> {
        let mut out: Vec<Interaction> = elements(doc)
            .into_iter()
            .map(|n| Interaction {
                hover: Some(n),
                ..Default::default()
            })
            .collect();
        out.push(Interaction::default());
        out
    }

    /// Step through `states` from the default one, restyling incrementally
    /// (sampled at `at`, transitions from the default-state tree); each step
    /// must equal a full restyle and report whether anything changed. Returns
    /// how many steps took the incremental path.
    fn walk(css: &str, states: &[Interaction], at: f32) -> usize {
        walk_in(HTML, css, states, at)
    }

    fn walk_in(html: &str, css: &str, states: &[Interaction], at: f32) -> usize {
        let mut doc = starfish_html::parse(html);
        let sheets = vec![parse_stylesheet(css)];
        let vp = Viewport::from_width(800.0);
        let from = style_tree_vp(&doc, &sheets, vp);
        let full = |doc: &Document| {
            let mut t = style_tree_vp(doc, &sheets, vp);
            apply_animations(doc, &sheets, &mut t, at, vp);
            if t.has_transitions() {
                apply_transitions(doc, &from, &mut t, at, vp);
            }
            t
        };
        let mut tree = full(&doc);
        let (mut old, mut incremental) = (Interaction::default(), 0);
        for &now in states {
            doc.set_interaction(now);
            let want = full(&doc);
            let changed = tree != want;
            match restyle_interaction(&doc, &sheets, vp, &mut tree, old, Some(at), Some(&from)) {
                Some(c) => {
                    assert!(tree == want, "{now:?}");
                    assert_eq!(!c.is_empty(), changed, "{now:?}"); // E103-M5
                    incremental += 1;
                }
                None => tree = want,
            }
            old = now;
        }
        incremental
    }

    #[test]
    fn state_changes_restyle_like_a_full_restyle() {
        let doc = starfish_html::parse(HTML);
        let mut states = hovers(&doc);
        let id = |s| by_id(&doc, s);
        states.extend([
            Interaction {
                focus: id("f"),
                ..Default::default()
            },
            Interaction {
                focus: id("l"),
                active: id("l"),
                ..Default::default()
            },
            Interaction {
                target: id("s1"),
                hover: id("a1"),
                ..Default::default()
            },
            Interaction::default(),
        ]);
        assert_eq!(walk(CSS, &states, 0.0), states.len());
    }

    #[test]
    fn animated_and_transitioned_styles_sample_like_a_full_restyle() {
        let css = format!(
            "{CSS} .a {{ transition: color 2s, background-color 1s }}
             .b {{ transition: all 1s; animation: k 2s }} .c {{ color: blue }}
             .a::before {{ transition: color 1s }}
             @keyframes k {{ from {{ opacity: 0 }} to {{ opacity: 1 }} }}"
        );
        let states = hovers(&starfish_html::parse(HTML));
        for at in [0.0, 0.5] {
            assert_eq!(walk(&css, &states, at), states.len());
        }
    }

    #[test]
    fn state_inside_has_or_nested_falls_back() {
        let states = hovers(&starfish_html::parse(HTML));
        assert_eq!(walk(".e:has(:hover) { color: red }", &states, 0.0), 0);
        assert_eq!(
            walk("li:nth-child(1 of :hover) { color: red }", &states, 0.0),
            0
        );
        assert_eq!(walk(":is(.a:hover .b) { color: red }", &states, 0.0), 0);
    }

    #[test]
    fn state_dependent_counters_fall_back_and_quotes_do_not() {
        // E154-M5: a restyled `q`'s quote marks are made with the depth they had.
        let html = "<p id='p'>a <q id='q'>b</q></p>";
        let doc = starfish_html::parse(html);
        let states = hovers(&doc);
        assert_eq!(
            walk_in(html, "q:hover { color: red }", &states, 0.0),
            states.len()
        );
        assert_eq!(
            walk_in(html, "p:hover q { color: red }", &states, 0.0),
            states.len()
        );
        let doc = starfish_html::parse(HTML);
        let at = |id| {
            vec![Interaction {
                hover: by_id(&doc, id),
                ..Default::default()
            }]
        };
        let states = hovers(&doc);
        let css = "li:hover { counter-increment: x 2 } li::after { content: counter(x) }";
        assert_eq!(walk(css, &states, 0.0), states.len() - 3);
        assert_eq!(
            walk("li:hover::after { content: counter(x) }", &states, 0.0),
            0
        );
        // A counter the change does not reach does not matter.
        let css = "li::after { content: counter(x) } .a:hover { color: red }";
        assert_eq!(walk(css, &at("a1"), 0.0), 1);
    }
}

#[cfg(test)]
mod e96_tests {
    use super::*;
    use starfish_css::parse_stylesheet;
    use starfish_html::parse;

    fn tags(doc: &Document, tag: &str) -> Vec<NodeId> {
        (0..doc.node_count())
            .map(NodeId::from_index)
            .filter(|&n| doc.tag_name(n) == Some(tag))
            .collect()
    }

    fn shared(t: &StyledTree, a: NodeId, b: NodeId) -> bool {
        Rc::ptr_eq(&t.styles[&a], &t.styles[&b])
    }

    /// E96-M4: siblings and cousins whose cascades read the same inputs hold
    /// one allocation; a different matched rule set gets its own.
    #[test]
    fn siblings_and_cousins_share_one_style() {
        let doc = parse("<div><p>a</p><p>b</p></div><div><p>c</p><p class=x>d</p></div>");
        let sheet = parse_stylesheet("p { color: red } div > .x { color: blue }");
        let t = style_tree(&doc, &[sheet]);
        let p = tags(&doc, "p");
        assert!(shared(&t, p[0], p[1]) && shared(&t, p[0], p[2]));
        assert!(!shared(&t, p[0], p[3]));
        assert_eq!(t.computed(p[3]).color, Rgba { r: 0, g: 0, b: 255, a: 255 });
    }

    /// E96-M4: inline style, presentational hints, `attr()` and `dir=auto`
    /// depend on the element itself, not only on the matched rules.
    #[test]
    fn element_specific_inputs_are_not_shared() {
        let doc = parse(
            "<p data-w=10>a</p><p data-w=20>b</p><p style='color:blue'>c</p><p>d</p>\
             <p dir=auto>abc</p><p dir=auto>\u{5e9}\u{5dc}\u{5d5}\u{5dd}</p>\
             <table><tr><td bgcolor=red>e</td><td>f</td></tr></table>",
        );
        let sheet = parse_stylesheet("p { width: attr(data-w px, 5px) }");
        let t = style_tree(&doc, &[sheet]);
        let (p, td) = (tags(&doc, "p"), tags(&doc, "td"));
        let w = |n: NodeId| t.computed(n).width.clone();
        assert_eq!((w(p[0]), w(p[1])), (Length::Px(10.0), Length::Px(20.0)));
        assert_eq!(t.computed(p[2]).color, Rgba { r: 0, g: 0, b: 255, a: 255 });
        assert_eq!(t.computed(p[3]).color, Rgba { r: 0, g: 0, b: 0, a: 255 });
        assert_eq!(t.computed(p[4]).direction, Direction::Ltr);
        assert_eq!(t.computed(p[5]).direction, Direction::Rtl);
        assert_ne!(
            t.computed(td[0]).background_color,
            t.computed(td[1]).background_color
        );
    }

    /// E96-M4: sampling a transition onto one of two elements sharing a style
    /// copies it; the other element and the unsampled style stay as they were.
    #[test]
    fn sampling_copies_a_shared_style() {
        let doc = parse("<p id=a>x</p><p id=b>y</p>");
        let vp = Viewport::from_width(800.0);
        let from = style_tree_vp(
            &doc,
            &[parse_stylesheet("p { width: 100px } #b { width: 200px }")],
            vp,
        );
        let to = [parse_stylesheet("p { width: 200px; transition: width 1s linear }")];
        let mut t = style_tree_vp(&doc, &to, vp);
        let p = tags(&doc, "p");
        assert!(shared(&t, p[0], p[1]));
        apply_transitions(&doc, &from, &mut t, 0.5, vp);
        assert_eq!(t.computed(p[0]).width, Length::Px(150.0));
        assert_eq!(t.computed(p[1]).width, Length::Px(200.0));
        assert_eq!(t.unsampled[&p[0]].width, Length::Px(200.0));
    }
}

#[cfg(test)]
mod e100_tests {
    use super::*;

    /// A script-style effect interpolates its keyframes at its progress, and
    /// a later effect wins on a property both set.
    #[test]
    fn overrides_interpolate_keyframes_in_order() {
        let doc = starfish_html::parse("<div id=a style='opacity: 0.2; left: 0'></div>");
        let div = (0..doc.node_count())
            .map(NodeId::from_index)
            .find(|&n| doc.tag_name(n) == Some("div"))
            .unwrap();
        let vp = Viewport::from_width(800.0);
        let mut tree = style_tree_vp(&doc, &[], vp);
        let half = |a: &str, b: &str| OverrideEffect {
            property: "opacity".into(),
            from: End { value: Some(a.into()), ..Default::default() },
            to: End { value: Some(b.into()), ..Default::default() },
            progress: 0.5,
            ..Default::default()
        };
        let effects = vec![half("0", "1"), half("0", "0.5")];
        let mut overrides = AnimationOverrides::default();
        overrides.effects.insert(div, effects);
        apply_overrides(&doc, &[], &mut tree, &overrides, vp);
        let s = tree.get(div).unwrap();
        assert!((s.opacity - 0.25).abs() < 1e-4, "{}", s.opacity);
    }
}
