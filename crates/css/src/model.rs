//! Stylesheet data model: the flat owned tree produced by the parser.

use std::cell::Cell;
use std::rc::Rc;

use crate::container::ContainerQuery;

/// E108-M3: see `Stylesheet::id`. Its `Debug` is always the same, so sheets
/// parsed from one text still print the same.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct SheetId(u64);

impl SheetId {
    pub(crate) fn new() -> SheetId {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        SheetId(NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed))
    }
}

impl std::fmt::Debug for SheetId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SheetId")
    }
}

/// A parsed stylesheet: a flat list of qualified rules in source order, plus
/// the captured `@font-face` rules (E6-M2). `rules` keeps its M2 semantics so
/// the cascade is unaffected; `font_faces` is consumed only by font loading.
#[derive(Debug)]
pub struct Stylesheet {
    /// E108-M3: tells this sheet from every other one parsed by the program.
    pub id: SheetId,
    /// E151-M5: the `media` of its `<link>` or `<style>`: when its rules apply.
    pub media: Option<MediaQuery>,
    /// E151-M16: the conditions of the `@import` that brought it in, and the layer.
    pub gates: Vec<Gate>,
    pub layer: Option<String>,
    pub rules: Vec<Rule>,
    /// E107-M1: `@import` URLs in source order, unresolved (filled by
    /// E107-M5). The page loader fetches each against the sheet's URL and
    /// cascades it before this sheet.
    pub imports: Vec<Import>,
    /// Captured `@font-face` rules in source order. Other at-rules are skipped.
    pub font_faces: Vec<FontFaceRule>,
    /// Captured `@media` blocks in source order (E13-M3). Each records the
    /// top-level rule index it appeared at, so the cascade can interleave its
    /// rules at the correct source-order position when the query matches.
    pub media_blocks: Vec<MediaBlock>,
    /// Captured `@keyframes` rules in source order (E17-M1). Consumed only by the
    /// animation pass; the cascade is unaffected. Empty on non-animated pages.
    pub keyframes: Vec<KeyframesRule>,
    /// Captured `@supports` blocks in source order (E24-M2).
    pub supports_blocks: Vec<SupportsBlock>,
    /// Captured named `@layer` blocks in source order (E24-M2). Anonymous,
    /// multi-name and dotted (nested) layer blocks are skipped (deferred).
    pub layer_blocks: Vec<LayerBlock>,
    /// Layer names as they are declared, from both `@layer a, b;` ordering
    /// statements and `@layer name { … }` blocks, E151-M16: with the conditions
    /// around them ([`Stylesheet::order_layers`]).
    pub layer_order: Vec<(String, Vec<Gate>)>,
    /// E205-M1: see [`Scope`].
    pub owner: Owner,
    /// E234-M2: it is one of the user agent, whatever it is among.
    pub user_agent: bool,
    /// The preludes of the `@scope`s it was imported into, the outermost first.
    pub scopes: Vec<String>,
    /// Captured `@property` registrations in source order (E30-M1). The last
    /// registration for a given name wins.
    pub property_rules: Vec<PropertyRule>,
    // E42-M3: captured `@counter-style` rules in source order. The last rule
    // for a given name wins. Empty on pages without `@counter-style`.
    pub counter_style_rules: Vec<CounterStyleRule>,
    /// E227-M4: the `@position-try` rules, in the same way.
    pub position_try_rules: Vec<PositionTryRule>,
}

impl Stylesheet {
    /// E151-M16: puts its layers into `order`, those whose conditions `hold`. Later
    /// ones have higher cascade priority.
    pub fn order_layers(&self, order: &mut Vec<String>, hold: impl Fn(&[Gate]) -> bool) {
        for (name, _) in self.layer_order.iter().filter(|l| hold(&l.1)) {
            crate::register_layer(order, name);
        }
    }

    /// E151-M16: this sheet as `import` of `by` brings it in: under its conditions, in
    /// its layer, and after the layers that `by` names before it.
    pub fn imported(mut self, by: &Stylesheet, import: &Import) -> Stylesheet {
        self.gates = [&by.gates[..], &import.gates].concat();
        let layers = [&by.layer, &import.layer].into_iter().flatten().cloned();
        self.layer = layers.reduce(|outer, name| format!("{outer}.{name}"));
        let mut order = by.layer_order[..import.layers].to_vec();
        if let Some(outer) = &self.layer {
            order.push((outer.clone(), self.gates.clone()));
            let blocks = self.layer_blocks.iter_mut().map(|b| &mut b.name);
            for name in blocks.chain(self.layer_order.iter_mut().map(|l| &mut l.0)) {
                *name = format!("{outer}.{name}");
            }
        }
        order.append(&mut self.layer_order);
        self.layer_order = order;
        self
    }
}

/// An `@import` (E107-M5).
#[derive(Debug, Clone)]
pub struct Import {
    pub url: String,
    /// E151-M16: its media list and its `supports()`, and its layer.
    pub gates: Vec<Gate>,
    pub layer: Option<String>,
    /// E205-M1: its `scope()`, as the prelude of a `@scope`.
    pub scope: Option<String>,
    /// How many of `Stylesheet::layer_order` are before it.
    pub layers: usize,
}

/// A parsed `@supports` prelude condition (E24-M2). Anything not modelled
/// (functions nobody knows, mixed `and`/`or` without parens, garbage)
/// becomes `Unknown`, which never matches.
#[derive(Debug, Clone)]
pub enum SupportsCondition {
    /// `( property : value )` — supported iff the engine accepts it.
    Decl(Declaration),
    Not(Box<SupportsCondition>),
    And(Vec<SupportsCondition>),
    Or(Vec<SupportsCondition>),
    Unknown,
}

/// A captured `@supports` block: its condition, the rules inside, the
/// top-level-rule source index at which it opened, and the at-block ordinal
/// (one counter across all captured at-blocks; merge tiebreaker).
#[derive(Debug)]
pub struct SupportsBlock {
    pub condition: SupportsCondition,
    pub rules: Vec<Rule>,
    pub source_index: usize,
    pub at_ordinal: usize,
    /// E121-M2: the conditions of the blocks it is in, all of which must hold.
    pub gates: Vec<Gate>,
}

/// E121-M2: the condition of a `@media` or `@supports` block another one is in.
#[derive(Debug, Clone)]
pub enum Gate {
    Media(MediaQuery),
    Supports(SupportsCondition),
}

/// A captured named `@layer name { … }` block (E24-M2).
#[derive(Debug)]
pub struct LayerBlock {
    pub name: String,
    pub rules: Vec<Rule>,
    pub source_index: usize,
    pub at_ordinal: usize,
    /// E151-M16: the conditions of the blocks around it and in it.
    pub gates: Vec<Gate>,
}

/// A captured `@keyframes` rule (E17-M1): its name and its ordered keyframes. A
/// multi-selector block (`0%,50%{…}`) is expanded to one [`Keyframe`] per offset.
#[derive(Debug)]
pub struct KeyframesRule {
    pub name: String,
    pub keyframes: Vec<Keyframe>,
}

/// One keyframe of a `@keyframes` rule: a normalized offset in `0.0..=1.0`
/// (`from`→0, `to`→1, `50%`→0.5) and its declaration block.
#[derive(Debug)]
pub struct Keyframe {
    pub offset: f32,
    pub declarations: Vec<Declaration>,
}

/// A parsed `@media` prelude: a comma-separated list of conditions (OR). An
/// empty `conditions` never matches.
#[derive(Debug, Clone, PartialEq)]
pub struct MediaQuery {
    pub conditions: Vec<MediaCondition>,
}

/// One condition of a media query: an optional leading `not`, a media type, and
/// zero or more `and`-joined features.
#[derive(Debug, Clone, PartialEq)]
pub struct MediaCondition {
    pub negated: bool,
    pub media_type: MediaType,
    pub features: Vec<MediaFeature>,
}

/// Media type. An unknown type is treated as `Print` (never matches screen).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum MediaType {
    All,
    Screen,
    Print,
}

/// A single media feature. Anything we don't model (unknown name, non-px unit)
/// becomes `Unknown`, which never matches.
#[derive(Debug, Clone, PartialEq)]
pub enum MediaFeature {
    MinWidth(f32),
    MaxWidth(f32),
    MinHeight(f32),
    MaxHeight(f32),
    Orientation(Orientation),
    /// Range-syntax width/height query (E27-M1): `(width >= 400px)`,
    /// `(400px <= width < 800px)`. Either bound may be absent (open range).
    Range(RangeFeature),
    // User-preference + interaction features (E27-M2).
    PrefersColorScheme(ColorScheme),
    /// `reduce` = `true`, `no-preference` = `false`.
    PrefersReducedMotion(bool),
    PrefersContrast(Contrast),
    Pointer(PointerKind),
    /// `hover` = `true`, `none` = `false`.
    Hover(bool),
    // Dimensional features (E27-M3). Aspect ratio is width/height; resolution is
    // in dppx (device pixels per CSS px).
    MinAspectRatio(f32),
    MaxAspectRatio(f32),
    MinResolution(f32),
    MaxResolution(f32),
    /// E107-M5: a discrete feature whose value is fixed for this engine
    /// (`scripting: enabled`, `update: fast`, `overflow-block: scroll`,
    /// `overflow-inline: scroll`, `display-mode: browser`): whether it matches.
    Fixed(bool),
    /// E151-M5: `(a) and (b)`, `(a) or (b)`, `not (a)` in parentheses or, of `or`,
    /// at the top.
    All(Vec<MediaFeature>),
    Any(Vec<MediaFeature>),
    Not(Box<MediaFeature>),
    Unknown,
}

/// `prefers-color-scheme` / `color-scheme` value (E27-M2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColorScheme {
    Light,
    Dark,
}

/// `prefers-contrast` value (E27-M2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Contrast {
    NoPreference,
    More,
    Less,
}

/// `pointer` value (E27-M2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PointerKind {
    None,
    Coarse,
    Fine,
}

/// A normalized range-syntax media feature (E27-M1).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RangeFeature {
    pub axis: RangeAxis,
    pub lower: Option<RangeBound>,
    pub upper: Option<RangeBound>,
}

/// One end of a [`RangeFeature`]: a px value and whether the bound is inclusive.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RangeBound {
    pub value: f32,
    pub inclusive: bool,
}

/// The axis a [`RangeFeature`] queries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RangeAxis {
    Width,
    Height,
    // E107-M5: the other range features, from the `min-` / `max-` / plain
    // `name: value`, range and boolean (`(color)` = value ≠ 0) forms. Ratios
    // are width / height, resolution is in dppx, the rest are integers.
    AspectRatio,
    DeviceWidth,
    DeviceHeight,
    DeviceAspectRatio,
    Resolution,
    Color,
    ColorIndex,
    Monochrome,
    Grid,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Orientation {
    Portrait,
    Landscape,
}

/// A captured `@media` block: its prelude query, the rules inside the block, and
/// the top-level-rule source index at which it opened.
#[derive(Debug)]
pub struct MediaBlock {
    pub query: MediaQuery,
    pub rules: Vec<Rule>,
    pub source_index: usize,
    /// At-block ordinal (one counter across all captured at-blocks; E24-M2).
    pub at_ordinal: usize,
    /// E121-M2: the conditions of the blocks it is in.
    pub gates: Vec<Gate>,
}

/// E205-M1: a `@scope` (CSS Cascade 6 §2.5): the elements its rules may match.
#[derive(Debug)]
pub struct Scope {
    /// What the elements it begins at match; `None`: where its sheet is.
    pub roots: Option<Vec<crate::selector::Selector>>,
    /// What those match that it ends before.
    pub limits: Vec<crate::selector::Selector>,
    /// The one it is in.
    pub outer: Option<Rc<Scope>>,
    pub owner: Owner,
}

/// The node (its index) whose sheet it is, which the one that puts the sheet in a
/// document says. `None`: it has none, as an adopted one.
pub type Owner = Rc<Cell<Option<u32>>>;

/// E227-M4: a `@position-try` rule with the declarations it takes.
#[derive(Debug)]
pub struct PositionTryRule {
    /// With the leading `--`.
    pub name: String,
    pub declarations: Vec<Declaration>,
}

/// Whether a `@position-try` takes a declaration of `name` (CSS Anchor Positioning 1 §6.3).
pub fn in_position_try(name: &str) -> bool {
    let size = name.strip_prefix("min-").or(name.strip_prefix("max-")).unwrap_or(name);
    matches!(size, "width" | "height" | "inline-size" | "block-size")
        || matches!(name, "top" | "right" | "bottom" | "left" | "inset" | "margin" | "position-area" | "position-anchor")
        || matches!(name, "align-self" | "justify-self" | "place-self")
        || name.starts_with("inset-")
        || name.starts_with("margin-") && name != "margin-trim"
}

/// A captured `@property` registration (E30-M1): a typed custom property with a
/// declared syntax, inheritance flag, and initial value.
#[derive(Debug)]
pub struct PropertyRule {
    /// The custom property name, including the leading `--`.
    pub name: String,
    /// The `syntax` descriptor, unquoted (e.g. `<length>`, `<color>`, `*`).
    pub syntax: String,
    pub inherits: bool,
    /// The `initial-value` as written. E151-M6: `None`: there is none, as
    /// `syntax: "*"` allows (an empty one is a value).
    pub initial: Option<String>,
}

// E42-M3: a captured `@counter-style <name> { … }` rule. Only the descriptors
// used by the list-marker formatter are kept (`range`/`pad`/`negative`/
// `speak-as`/`fallback`/`extends` are deferred).
#[derive(Debug, Clone)]
pub struct CounterStyleRule {
    /// The counter-style name (an ident, e.g. `box`), lowercased.
    pub name: String,
    /// The `system` descriptor, lowercased (`cyclic`/`fixed`/`symbolic`/
    /// `alphabetic`/`numeric`). Defaults to `symbolic` when unspecified.
    pub system: String,
    /// The `symbols` list (quotes stripped). Empty when only `additive-symbols`
    /// is given (not supported here) or none specified.
    pub symbols: Vec<String>,
    /// The `additive-symbols` list as `(weight, symbol)` pairs (captured but the
    /// formatter MVP does not consume it).
    pub additive_symbols: Vec<(i32, String)>,
    /// The `prefix` descriptor (quotes stripped). Default empty.
    pub prefix: String,
    /// The `suffix` descriptor (quotes stripped). `None` ⇒ use the UA default
    /// marker suffix (". ").
    pub suffix: Option<String>,
}

/// A captured `@font-face` rule (E6-M2): what is used for loading and matching, and
/// what it says (`raw`).
#[derive(Debug, Clone, PartialEq)]
pub struct FontFaceRule {
    /// The author-chosen family name (the `font-family` descriptor), unquoted.
    pub family: String,
    /// The `src` list in source order; the loader tries them front-to-back.
    pub src: Vec<FontSrc>,
    /// `font-weight` descriptor → numeric. `None` ⇒ default 400 at match time.
    pub weight: Option<u16>,
    /// `font-style` descriptor. `None` ⇒ default Normal at match time.
    pub style: Option<FontFaceStyle>,
    pub descriptors: FaceDescriptors,
    /// E152-M4: every descriptor as it was written, for scripts.
    pub raw: Vec<(String, String)>,
}

/// E149-M2: the descriptors that say what a face is used for and how it is drawn.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FaceDescriptors {
    /// The least and the most a variable font is asked for: `font-weight`,
    /// `font-stretch` in percent, the angles of `font-style: oblique`. `None`: all it has.
    pub weight: Option<(f32, f32)>,
    pub stretch: Option<(f32, f32)>,
    pub slant: Option<(f32, f32)>,
    /// `font-variation-settings`
    pub variations: Vec<([u8; 4], f32)>,
    /// E152-M1: `font-feature-settings`
    pub features: Vec<([u8; 4], u32)>,
    /// `unicode-range`: the characters it is for; empty: all.
    pub unicode_range: Vec<(u32, u32)>,
    /// `size-adjust`; 1 is 100%.
    pub size_adjust: Option<f32>,
    /// `ascent-override`, `descent-override`, `line-gap-override`; 1 is 100%.
    pub metrics: [Option<f32>; 3],
}

/// E149-M2: a keyword of `font-stretch`, in percent.
pub fn font_stretch_keyword(word: &str) -> Option<f32> {
    Some(match word.to_ascii_lowercase().as_str() {
        "ultra-condensed" => 50.0,
        "extra-condensed" => 62.5,
        "condensed" => 75.0,
        "semi-condensed" => 87.5,
        "normal" => 100.0,
        "semi-expanded" => 112.5,
        "expanded" => 125.0,
        "extra-expanded" => 150.0,
        "ultra-expanded" => 200.0,
        _ => return None,
    })
}

/// One `src` entry of an `@font-face` rule.
#[derive(Debug, Clone, PartialEq)]
pub enum FontSrc {
    /// `url("…") format("…")` — the URL string + optional format hint
    /// (lowercased, e.g. "truetype", "woff2"); used to skip unsupported formats.
    Url { url: String, format: Option<String> },
    /// `local("…")` — a system face name to look up in the system DB.
    Local(String),
}

/// `font-style` as it can appear in an `@font-face` descriptor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FontFaceStyle {
    Normal,
    Italic,
    Oblique,
}

/// One qualified rule: a comma-separated selector list plus a `{ … }` block.
#[derive(Debug)]
pub struct Rule {
    pub selectors: Vec<crate::selector::Selector>,
    pub declarations: Vec<Declaration>,
    /// E205-M1: the `@scope` it is in.
    pub scope: Option<Rc<Scope>>,
    /// The queries of the `@container` blocks it is in (E25-M1): all have to hold for an
    /// element, each of them a list of which one has to.
    pub queries: Option<Rc<Vec<Vec<ContainerQuery>>>>,
}

/// The properties that have a legacy `-webkit-` alias (Compatibility §3.1) which
/// means just the same.
// shortcut: the old `-webkit-box-*` flexbox is not among them.
pub const PREFIXED: &[&str] = &[
    "align-content", "align-items", "align-self", "animation", "animation-delay",
    "animation-direction", "animation-duration", "animation-fill-mode",
    "animation-iteration-count", "animation-name", "animation-play-state",
    "animation-timing-function", "appearance", "backdrop-filter", "backface-visibility",
    "background-clip", "background-origin", "background-size", "border-bottom-left-radius",
    "border-bottom-right-radius", "border-radius", "border-top-left-radius",
    "border-top-right-radius", "box-shadow", "box-sizing", "clip-path", "column-count",
    "column-gap", "column-rule", "column-rule-color", "column-rule-style", "column-rule-width",
    "column-span", "column-width", "columns", "filter", "flex", "flex-basis", "flex-direction",
    "flex-flow", "flex-grow", "flex-shrink", "flex-wrap", "hyphens", "justify-content", "mask",
    "mask-clip", "mask-composite", "mask-image", "mask-mode", "mask-origin", "mask-position",
    "mask-repeat", "mask-size", "order", "perspective", "perspective-origin", "shape-outside",
    "text-emphasis", "text-emphasis-color", "text-emphasis-position", "text-emphasis-style",
    "transform", "transform-origin", "transform-style", "transition", "transition-delay",
    "transition-duration", "transition-property", "transition-timing-function", "user-select",
];

/// The name of the property written as `name`: a custom one as it is, else in lower
/// case and, for a legacy alias (E108-M7; also CSS Align 3 §8.5, CSS Text 3 §5.5),
/// the name it stands for.
pub fn property_name(name: &str) -> String {
    if name.starts_with("--") {
        return name.to_owned();
    }
    let name = name.to_ascii_lowercase();
    match name.as_str() {
        "grid-gap" => return "gap".to_owned(),
        "grid-row-gap" => return "row-gap".to_owned(),
        "grid-column-gap" => return "column-gap".to_owned(),
        "word-wrap" => return "overflow-wrap".to_owned(),
        _ => {}
    }
    match name.strip_prefix("-webkit-") {
        Some(n) if PREFIXED.contains(&n) => n.to_owned(),
        _ => name,
    }
}

/// A single `name: value` (possibly `!important`) declaration.
#[derive(Debug, Clone, PartialEq)]
pub struct Declaration {
    /// Property name. Lowercased for normal properties (`"color"`); custom
    /// properties (`--*`) keep their original case (they are case-sensitive).
    pub name: String,
    pub value: Value,
    /// Trailing `!important`.
    pub important: bool,
}

/// A declaration value: the verbatim text plus a best-effort typed split.
#[derive(Debug, Clone, PartialEq)]
pub struct Value {
    /// The value verbatim — trimmed, comments stripped, `!important` removed.
    /// The source of truth.
    pub raw: String,
    /// Best-effort typed interpretation of `raw`. `Component::Raw` for anything
    /// not specialized. Never lossy: `raw` is always present.
    pub components: Vec<Component>,
}

/// A generic CSS component value.
#[derive(Debug, Clone, PartialEq)]
pub enum Component {
    /// Bare identifier / keyword: `block`, `auto`, `solid`.
    Keyword(String),
    /// `<number>` with no unit: `1.5`, `0`, `400`.
    Number(f32),
    /// `<length>`/`<percentage>` etc: value + unit. `50%` → unit `"%"`.
    Dimension { value: f32, unit: String },
    /// Color literal, pre-resolved to RGBA.
    Color(Rgba),
    /// A function kept but not specialized: `url(…)`, `calc(…)`.
    Function { name: String, raw_args: String },
    /// A top-level `,` (comma lists like font stacks).
    Comma,
    /// A quoted string: `"Helvetica Neue"`.
    Str(String),
    /// Unclassified token text — M3 can decide.
    Raw(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rgba {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}
