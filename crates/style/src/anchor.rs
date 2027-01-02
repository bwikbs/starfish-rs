//! E227: CSS Anchor Positioning 1. What asks for an anchor keeps its text until layout knows
//! where that is ([`AnchorData::pending`]); layout makes the style of a box from it, and that
//! of each other way to place it.

use starfish_css::{replace_anchors, split_ws_top, AnchorFn, Declaration, Stylesheet};
use starfish_dom::{Document, NodeId};

use crate::properties::{apply_declaration, copy_property, EmContext};
use crate::{AlignSelf, ComputedStyle, Direction, Length, Viewport, WritingMode};

/// `anchor-scope`.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum AnchorScope {
    #[default]
    None,
    All,
    Names(Vec<String>),
}

impl AnchorScope {
    pub fn has(&self, name: &str) -> bool {
        match self {
            AnchorScope::None => false,
            AnchorScope::All => true,
            AnchorScope::Names(names) => names.iter().any(|n| n == name),
        }
    }
}

/// `position-anchor`.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum PositionAnchor {
    /// The implicit anchor if there is a `position-area`, else none.
    #[default]
    Normal,
    None,
    /// The implicit anchor.
    Auto,
    Name(String),
}

/// `position-visibility`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PositionVisibility {
    pub anchors_valid: bool,
    pub anchors_visible: bool,
    pub no_overflow: bool,
}

impl Default for PositionVisibility {
    fn default() -> Self {
        PositionVisibility { anchors_valid: false, anchors_visible: true, no_overflow: false }
    }
}

/// `position-try-order`.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum TryOrder {
    #[default]
    Normal,
    MostWidth,
    MostHeight,
    MostBlockSize,
    MostInlineSize,
}

/// A `<try-tactic>`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Tactic {
    FlipBlock,
    FlipInline,
    FlipStart,
    FlipX,
    FlipY,
}

/// One of the `position-try-fallbacks`.
#[derive(Clone, Debug, PartialEq)]
pub enum TryOption {
    /// The name of a `@position-try` (empty: none), and what is done to all that is set then.
    Rule(String, Vec<Tactic>),
    Area(PositionArea),
}

/// See [`ComputedStyle::anchor`]: everything of an element that is an anchor or asks for one.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AnchorData {
    /// `anchor-name`.
    pub names: Vec<String>,
    pub scope: AnchorScope,
    pub default: PositionAnchor,
    pub area: Option<PositionArea>,
    pub fallbacks: Vec<TryOption>,
    pub order: TryOrder,
    pub visibility: PositionVisibility,
    /// The declarations with an `anchor()` or `anchor-size()` in them, by their physical
    /// longhand.
    pub pending: Vec<(&'static str, String)>,
    /// Of the names in `names`, `scope`, `default`, `fallbacks` and `pending`: the shadow tree
    /// they are of, where a rule in there set them on an element outside it.
    // shortcut: one for all in `pending`, the last one's; keep it with each when a page sets the
    // insets of an element from two trees.
    pub trees: [Option<NodeId>; 5],
    /// The properties that a `@position-try` does not set: those with an `!important`
    /// declaration or an animation.
    pub held: Vec<String>,
}

impl AnchorData {
    /// The tree the names of the kind `of` (see `trees`) are of; `own` is the element's.
    pub fn tree(&self, of: usize, own: Option<NodeId>) -> Option<NodeId> {
        // (E229: the root node stands for the document.)
        self.trees[of].map_or(own, |t| Some(t).filter(|t| t.index() != 0))
    }

    /// Whether the box asks for an anchor or for one of several ways to place it: `anchor()`,
    /// `position-area` or a default one, which alone makes its containing block all that a
    /// scroll container scrolls over.
    pub fn asks(&self) -> bool {
        let named = matches!(self.default, PositionAnchor::Name(_) | PositionAnchor::Auto);
        named || self.visibility.no_overflow || self.area.is_some() || !self.pending.is_empty() || !self.fallbacks.is_empty()
    }
}

/// The physical properties that take the functions, the insets and margins as top, right,
/// bottom, left.
const SIDES: [[&str; 4]; 2] =
    [["top", "right", "bottom", "left"], ["margin-top", "margin-right", "margin-bottom", "margin-left"]];
const SIZES: [[&str; 2]; 3] = [["width", "height"], ["min-width", "min-height"], ["max-width", "max-height"]];

/// Which of `name`'s physical longhand is the one of an element with these lines: one of the
/// properties above.
fn physical(name: &str, mode: WritingMode, direction: Direction) -> Option<&'static str> {
    let same = SIDES.iter().flatten().chain(SIZES.iter().flatten()).find(|n| **n == name);
    if let Some(name) = same {
        return Some(name);
    }
    let size = |name: &str| ["width", "height"].map(|n| n == name);
    debug_assert_eq!(size("width"), [true, false]);
    for (kind, before) in ["", "min-", "max-"].into_iter().enumerate() {
        match name.strip_prefix(before) {
            Some("inline-size") => return Some(SIZES[kind][usize::from(mode.is_vertical())]),
            Some("block-size") => return Some(SIZES[kind][usize::from(!mode.is_vertical())]),
            _ => {}
        }
    }
    let (kind, rest) = match name.strip_prefix("inset-") {
        Some(rest) => (0, rest),
        None => (1, name.strip_prefix("margin-")?),
    };
    let (axis, end) = rest.split_once('-')?;
    let start = match end {
        "start" => true,
        "end" => false,
        _ => return None,
    };
    let side = crate::properties::side_of(mode, direction, axis == "inline", start);
    ["block", "inline"].contains(&axis).then(|| SIDES[kind][side])
}

/// Whether a longhand takes `f` and what is in it: `anchor()` or `anchor-size()`.
pub(crate) fn takes(name: &str, f: &AnchorFn) -> bool {
    let inset = ["top", "right", "bottom", "left"].contains(&name) || name.starts_with("inset");
    let sized = || name.starts_with("margin") || ["width", "height", "inline-size", "block-size"].iter().any(|s| name.ends_with(s));
    let inner = |or: &String| replace_anchors(or, &mut |f| takes(name, f).then(String::new)).is_some();
    f.or.as_ref().is_none_or(inner) && (inset || f.size && sized() && !name.starts_with("contain-") && !name.starts_with("border"))
}

/// The longhands `name` stands for, in an element with these lines.
fn slots(name: &str, style: &ComputedStyle) -> Vec<&'static str> {
    if name == "all" {
        return SIDES.iter().flatten().chain(SIZES.iter().flatten()).copied().collect();
    }
    let of = |n: &str| physical(n, style.writing_mode, style.direction);
    match crate::shorthands::longhands(name) {
        Some(all) => all.iter().filter_map(|n| of(n)).collect(),
        None => of(name).into_iter().collect(),
    }
}

/// E227-M1: before `name` is set to `value`: it is kept when it asks for an anchor (then it
/// is as if it were not set), and what was kept of it is not any more.
pub(crate) fn defer(style: &mut ComputedStyle, name: &str, value: impl FnOnce() -> String, asks: bool) -> bool {
    let kept = style.anchor.as_ref().is_some_and(|a| !a.pending.is_empty());
    if !asks && !kept {
        return false;
    }
    let to = slots(name, style);
    if let Some(a) = style.anchor.as_mut() {
        a.pending.retain(|(n, _)| !to.contains(n));
    }
    if !asks || to.is_empty() {
        return false;
    }
    let value = value();
    let parts = match crate::shorthands::expand(name, &value) {
        Some(parts) => parts,
        None => vec![(to[0], value)],
    };
    let initial = ComputedStyle::initial();
    for (part, value) in parts {
        let Some(slot) = physical(part, style.writing_mode, style.direction) else { continue };
        copy_property(style, &initial, slot);
        data(style).pending.push((slot, value));
    }
    true
}

/// Whether a function has an `anchor()` or `anchor-size()`, or is one.
pub(crate) fn asks(name: &str, args: &str) -> bool {
    name.eq_ignore_ascii_case("anchor") || name.eq_ignore_ascii_case("anchor-size") || starfish_css::has_anchor(args)
}

/// `name` of `dst` as it is in `src`: what those properties are about.
pub(crate) fn copy(dst: &mut ComputedStyle, src: &ComputedStyle, name: &str) {
    if dst.anchor.is_none() && src.anchor.is_none() {
        return;
    }
    let (to, none) = (slots(name, dst), AnchorData::default());
    let from = src.anchor.as_deref().unwrap_or(&none);
    let a = data(dst);
    a.pending.retain(|(n, _)| !to.contains(n));
    a.pending.extend(from.pending.iter().filter(|(n, _)| to.contains(n)).cloned());
    match name {
        "anchor-name" => (a.names, a.trees[0]) = (from.names.clone(), from.trees[0]),
        "anchor-scope" => (a.scope, a.trees[1]) = (from.scope.clone(), from.trees[1]),
        "position-anchor" => (a.default, a.trees[2]) = (from.default.clone(), from.trees[2]),
        "position-area" | "inset-area" => a.area = from.area,
        "position-try-fallbacks" => a.fallbacks.clone_from(&from.fallbacks),
        "position-try-order" => a.order = from.order,
        "position-try" => (a.order, a.fallbacks) = (from.order, from.fallbacks.clone()),
        "position-visibility" => a.visibility = from.visibility,
        "all" => *a = from.clone(),
        _ => {}
    }
    if *a == none {
        dst.anchor = None;
    }
}

/// At the end of the cascade: an element that is not absolutely positioned has no anchor, and its
/// declarations kept for one are as without.
pub(crate) fn settle(style: &mut ComputedStyle, ctx: EmContext<'_>) {
    let placed = matches!(style.position, crate::Position::Absolute | crate::Position::Fixed);
    if placed || style.anchor.as_ref().is_none_or(|a| a.pending.is_empty()) {
        return;
    }
    let pending = std::mem::take(&mut data(style).pending);
    replace(style, pending, ctx, &mut |_, _| None);
}

/// `name` is set by what wins over a `@position-try` (CSS Anchor Positioning 1 §5.2).
pub(crate) fn hold(style: &mut ComputedStyle, name: &str) {
    let a = style.anchor.as_mut().filter(|a| !a.fallbacks.is_empty() && starfish_css::in_position_try(name));
    if let Some(a) = a.filter(|a| !a.held.iter().any(|h| h == name)) {
        a.held.push(name.to_string());
    }
}

/// Applies `pending` with what each of its functions stands for, as `ask` has it.
fn replace(out: &mut ComputedStyle, pending: Vec<(&'static str, String)>, ctx: EmContext<'_>, ask: &mut Ask) {
    for (name, value) in pending {
        let Some(value) = resolved(&value, name, ask) else { continue };
        let sheet = starfish_css::parse_stylesheet(&format!("*{{{name}:{value}"));
        for decl in sheet.rules.iter().flat_map(|r| &r.declarations) {
            apply_declaration(out, decl, ctx, &Default::default());
        }
    }
}

/// The declaration of `name` just applied to `style` is from the tree `context` of `element`
/// (`MatchedDecl::context`).
pub(crate) fn from_tree(style: &mut ComputedStyle, name: &str, context: i32, doc: &Document, element: NodeId) {
    if let Some(i) = ["view-transition-name", "view-transition-class"].iter().position(|n| *n == name) {
        style.view_transition_inside[i] = crate::cascade::tree_of(doc, element, context).is_some(); // E234-M3
    }
    let Some(a) = style.anchor.as_mut() else { return };
    let of = match name {
        "anchor-name" => 0,
        "anchor-scope" => 1,
        "position-anchor" => 2,
        "position-try" | "position-try-fallbacks" => 3,
        _ if !a.pending.is_empty() && !slots(name, style).is_empty() => 4,
        _ => return,
    };
    // (`None` where it is the element's own.)
    let tree = (context != 0).then(|| crate::cascade::tree_of(doc, element, context).unwrap_or(doc.root()));
    data(style).trees[of] = tree;
}

pub use starfish_css::anchors_seen as seen;

pub(crate) fn data(style: &mut ComputedStyle) -> &mut AnchorData {
    style.anchor.get_or_insert_with(Default::default)
}

/// A comma-separated list of `--name`s.
fn names(value: &str) -> Option<Vec<String>> {
    value.split(',').map(|n| {
        let [n] = split_ws_top(n)[..] else { return None };
        (n.len() > 2 && n.starts_with("--") && !n.contains('(')).then(|| n.to_string())
    }).collect()
}

fn tactic(word: &str) -> Option<Tactic> {
    Some(match word {
        "flip-block" => Tactic::FlipBlock,
        "flip-inline" => Tactic::FlipInline,
        "flip-start" => Tactic::FlipStart,
        "flip-x" => Tactic::FlipX,
        "flip-y" => Tactic::FlipY,
        _ => return None,
    })
}

fn fallback(text: &str) -> Option<TryOption> {
    if let Some(area) = PositionArea::parse(text) {
        return Some(TryOption::Area(area));
    }
    let (mut name, mut tactics, mut before) = (None, Vec::new(), false);
    for word in split_ws_top(text) {
        match tactic(&word.to_ascii_lowercase()) {
            // (The name is before all of them or after.)
            Some(t) if !(tactics.contains(&t) || name.is_some() && before && !tactics.is_empty()) => tactics.push(t),
            None if word.starts_with("--") && word.len() > 2 && name.is_none() => {
                before = !tactics.is_empty();
                name = Some(word.to_string());
            }
            _ => return None,
        }
    }
    (name.is_some() || !tactics.is_empty()).then(|| TryOption::Rule(name.unwrap_or_default(), tactics))
}

/// E227-M6: what `@container anchored(fallback: …)` names.
pub(crate) enum Asked {
    Rule(TryOption),
    /// Twice, with one thing and another for each `any` in it.
    Area([PositionArea; 2]),
}

/// That of `value`. `Some(None)`: `none`; `None`: it is not valid.
pub(crate) fn asked(value: &str) -> Option<Option<Asked>> {
    if value == "none" {
        return Some(None);
    }
    let mut words: Vec<&str> = value.split(' ').collect();
    // (A word for one axis says nothing about the other.)
    if words == ["any"] || matches!(words[..], [w] if AreaWord::parse(w).is_some_and(AreaWord::sure)) {
        words.push("any");
    }
    let with = |other| PositionArea::parse(&words.iter().map(|&w| if w == "any" { other } else { w }).collect::<Vec<_>>().join(" "));
    if let (Some(a), Some(b)) = (with("center"), with("span-all")) {
        return Some(Some(Asked::Area([a, b])));
    }
    fallback(value).map(|o| Some(Asked::Rule(o)))
}

impl std::fmt::Display for TryOption {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            TryOption::Area(area) => write!(f, "{}", area.text(false)),
            TryOption::Rule(name, tactics) => {
                let words = tactics.iter().map(|t| match t {
                    Tactic::FlipBlock => "flip-block",
                    Tactic::FlipInline => "flip-inline",
                    Tactic::FlipStart => "flip-start",
                    Tactic::FlipX => "flip-x",
                    Tactic::FlipY => "flip-y",
                });
                let all: Vec<_> = Some(name.as_str()).filter(|n| !n.is_empty()).into_iter().chain(words).collect();
                write!(f, "{}", all.join(" "))
            }
        }
    }
}

fn order(word: &str) -> Option<TryOrder> {
    Some(match word {
        "normal" => TryOrder::Normal,
        "most-width" => TryOrder::MostWidth,
        "most-height" => TryOrder::MostHeight,
        "most-block-size" => TryOrder::MostBlockSize,
        "most-inline-size" => TryOrder::MostInlineSize,
        _ => return None,
    })
}

fn visibility(value: &str) -> Option<PositionVisibility> {
    let mut v = PositionVisibility { anchors_visible: false, ..Default::default() };
    for word in split_ws_top(value) {
        let slot = match word {
            "always" if value.trim() == "always" => return Some(v),
            "anchors-valid" => &mut v.anchors_valid,
            "anchors-visible" => &mut v.anchors_visible,
            "no-overflow" => &mut v.no_overflow,
            _ => return None,
        };
        if std::mem::replace(slot, true) {
            return None;
        }
    }
    (v != PositionVisibility { anchors_visible: false, ..Default::default() }).then_some(v)
}

/// Sets the property `name` of these when `value` is valid for it. `None`: it is another one.
fn set(a: &mut AnchorData, name: &str, value: &str) -> Option<bool> {
    let lower = value.trim().to_ascii_lowercase();
    let none = lower == "none";
    macro_rules! put {
        ($slot:ident, $value:expr) => {
            match $value {
                Some(v) => a.$slot = v,
                None => return Some(false),
            }
        };
    }
    match name {
        "anchor-name" => put!(names, if none { Some(Vec::new()) } else { names(value) }),
        "anchor-scope" => put!(scope, match &*lower {
            "none" => Some(AnchorScope::None),
            "all" => Some(AnchorScope::All),
            _ => names(value).map(AnchorScope::Names),
        }),
        "position-anchor" => put!(default, match &*lower {
            "normal" => Some(PositionAnchor::Normal),
            "none" => Some(PositionAnchor::None),
            "auto" => Some(PositionAnchor::Auto),
            _ => names(value).filter(|n| n.len() == 1).map(|mut n| PositionAnchor::Name(n.remove(0))),
        }),
        "position-area" | "inset-area" => put!(area, if none { Some(None) } else { PositionArea::parse(&lower).map(Some) }),
        "position-try-fallbacks" => {
            put!(fallbacks, if none { Some(Vec::new()) } else { value.split(',').map(fallback).collect() })
        }
        "position-try-order" => put!(order, order(&lower)),
        "position-visibility" => put!(visibility, visibility(&lower)),
        "position-try" => {
            let (first, rest) = lower.split_once(char::is_whitespace).unwrap_or((&lower, ""));
            let (way, rest) = match order(first) {
                Some(_) if rest.is_empty() => return Some(false),
                Some(way) => (way, &value.trim()[first.len()..]),
                None => (TryOrder::Normal, value),
            };
            let mut list = AnchorData::default();
            if set(&mut list, "position-try-fallbacks", rest) != Some(true) {
                return Some(false);
            }
            (a.order, a.fallbacks) = (way, list.fallbacks);
        }
        _ => return None,
    }
    Some(true)
}

/// Whether `value` is valid for `name`; `None`: that is none of these properties.
pub(crate) fn valid(name: &str, value: &str) -> Option<bool> {
    set(&mut AnchorData::default(), name, value)
}

/// Sets `name`, if it is one of these properties.
pub(crate) fn apply(style: &mut ComputedStyle, name: &str, value: impl FnOnce() -> String) -> bool {
    if !(name.starts_with("position-") || name.starts_with("anchor-") || name == "inset-area") {
        return false;
    }
    let mut a = style.anchor.as_deref().cloned().unwrap_or_default();
    let done = set(&mut a, name, &value()) == Some(true);
    if done {
        style.anchor = None;
        if a != AnchorData::default() {
            *data(style) = a;
        }
    }
    done
}

/// `name` as it is computed (`specified`: as it is written in a declaration).
pub fn text(a: Option<&AnchorData>, name: &str) -> Option<String> {
    let none = AnchorData::default();
    let a = a.unwrap_or(&none);
    let or_none = |list: Vec<String>| if list.is_empty() { "none".to_string() } else { list.join(", ") };
    Some(match name {
        "anchor-name" => or_none(a.names.clone()),
        "anchor-scope" => match &a.scope {
            AnchorScope::None => "none".into(),
            AnchorScope::All => "all".into(),
            AnchorScope::Names(n) => n.join(", "),
        },
        "position-anchor" => match &a.default {
            PositionAnchor::Normal => "normal".into(),
            PositionAnchor::None => "none".into(),
            PositionAnchor::Auto => "auto".into(),
            PositionAnchor::Name(n) => n.clone(),
        },
        "position-area" => a.area.map_or("none".into(), |area| area.text(true)),
        "position-try-fallbacks" => or_none(a.fallbacks.iter().map(|f| f.to_string()).collect()),
        "position-try-order" => match a.order {
            TryOrder::Normal => "normal",
            TryOrder::MostWidth => "most-width",
            TryOrder::MostHeight => "most-height",
            TryOrder::MostBlockSize => "most-block-size",
            TryOrder::MostInlineSize => "most-inline-size",
        }.into(),
        "position-visibility" => {
            let v = a.visibility;
            let all = [(v.anchors_valid, "anchors-valid"), (v.anchors_visible, "anchors-visible"), (v.no_overflow, "no-overflow")];
            let words: Vec<_> = all.into_iter().filter(|w| w.0).map(|w| w.1).collect();
            if words.is_empty() { "always".into() } else { words.join(" ") }
        }
        _ => return None,
    })
}

/// `value` of `position-try` for its two longhands.
pub(crate) fn expand(value: &str) -> Option<Vec<String>> {
    let mut a = AnchorData::default();
    let ok = set(&mut a, "position-try", value) == Some(true);
    ok.then(|| ["position-try-order", "position-try-fallbacks"].iter().filter_map(|n| text(Some(&a), n)).collect())
}

pub(crate) fn shorthand(order: &str, fallbacks: &str) -> String {
    if order == "normal" { fallbacks.into() } else { format!("{order} {fallbacks}") }
}

/// `value` of `name` as a declaration has it. `None`: that is none of these properties.
pub fn specified(name: &str, value: &str) -> Option<String> {
    let mut a = AnchorData::default();
    if set(&mut a, name, value)? {
        return match name {
            "position-area" | "inset-area" => Some(a.area.map_or("none".into(), |area| area.text(false))),
            "position-try" => expand(value).map(|v| shorthand(&v[0], &v[1])),
            _ => text(Some(&a), name),
        };
    }
    None
}

// --- `position-area` ---

/// What a word of a `position-area` says about its axis.
#[derive(Clone, Copy, Debug, PartialEq)]
enum AreaAxis {
    X,
    Y,
    Block,
    Inline,
    /// The one its place tells.
    Any,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Way {
    /// The left or the top.
    Low,
    High,
    Start,
    End,
    Center,
    All,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct AreaWord {
    axis: AreaAxis,
    way: Way,
    /// `span-`: with the middle.
    span: bool,
    /// `self-`: by the writing mode of the box, not of its containing block.
    own: bool,
}

/// `position-area`: the word for the x or the block axis, and that for the other one.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PositionArea([AreaWord; 2]);

const ALL: AreaWord = AreaWord { axis: AreaAxis::Any, way: Way::All, span: false, own: false };

impl AreaWord {
    fn parse(word: &str) -> Option<AreaWord> {
        if let Some(way) = [("center", Way::Center), ("span-all", Way::All)].into_iter().find(|w| w.0 == word) {
            return Some(AreaWord { way: way.1, ..ALL });
        }
        let (span, rest) = word.strip_prefix("span-").map_or((false, word), |r| (true, r));
        let side = match rest {
            "left" => Some((AreaAxis::X, Way::Low)),
            "right" => Some((AreaAxis::X, Way::High)),
            "top" => Some((AreaAxis::Y, Way::Low)),
            "bottom" => Some((AreaAxis::Y, Way::High)),
            _ => None,
        };
        if let Some((axis, way)) = side {
            return Some(AreaWord { axis, way, span, own: false });
        }
        let (own, rest) = rest.strip_prefix("self-").map_or((false, rest), |r| (true, r));
        let (axis, rest) = match rest.split_once('-') {
            Some(("x", r)) => (AreaAxis::X, r),
            Some(("y", r)) => (AreaAxis::Y, r),
            Some(("block", r)) => (AreaAxis::Block, r),
            Some(("inline", r)) => (AreaAxis::Inline, r),
            Some(_) => return None,
            None => (AreaAxis::Any, rest),
        };
        let way = match rest {
            "start" => Way::Start,
            "end" => Way::End,
            _ => return None,
        };
        Some(AreaWord { axis, way, span, own })
    }

    /// Whether it is for one axis whatever is beside it.
    fn sure(self) -> bool {
        self.axis != AreaAxis::Any
    }

    fn text(self, computed: bool) -> String {
        let logical = matches!(self.axis, AreaAxis::Block | AreaAxis::Inline);
        let axis = match self.axis {
            _ if logical && computed => "",
            AreaAxis::Block => "block-",
            AreaAxis::Inline => "inline-",
            AreaAxis::X if matches!(self.way, Way::Start | Way::End) => "x-",
            AreaAxis::Y if matches!(self.way, Way::Start | Way::End) => "y-",
            _ => "",
        };
        let way = match (self.way, self.axis) {
            (Way::Low, AreaAxis::X) => "left",
            (Way::Low, _) => "top",
            (Way::High, AreaAxis::X) => "right",
            (Way::High, _) => "bottom",
            (Way::Start, _) => "start",
            (Way::End, _) => "end",
            (Way::Center, _) => "center",
            (Way::All, _) => "span-all",
        };
        format!("{}{}{axis}{way}", if self.span { "span-" } else { "" }, if self.own { "self-" } else { "" })
    }
}

impl PositionArea {
    fn parse(value: &str) -> Option<PositionArea> {
        use AreaAxis::*;
        let lower = value.to_ascii_lowercase();
        let words: Option<Vec<_>> = split_ws_top(&lower).into_iter().map(AreaWord::parse).collect();
        let free = |w: AreaWord| matches!(w.way, Way::Center | Way::All);
        Some(PositionArea(match words?[..] {
            [a] if a.axis == Any => [a, a],
            [a] if matches!(a.axis, X | Block) => [a, ALL],
            [a] => [ALL, a],
            [a, b] if free(a) && free(b) => [a, b],
            [a, b] if free(a) || free(b) => match (a.axis, b.axis) {
                (X | Block, _) | (_, Y | Inline) | (Any, Any) => [a, b],
                _ => [b, a],
            },
            [a, b] => match (a.axis, b.axis) {
                (X, Y) => [a, b],
                (Y, X) => [b, a],
                (Block, Inline) if a.own == b.own => [a, b],
                (Inline, Block) if a.own == b.own => [b, a],
                (Any, Any) if a.own == b.own => [a, b],
                _ => return None,
            },
            _ => return None,
        }))
    }

    fn text(&self, computed: bool) -> String {
        let [a, b] = self.0;
        let free = |w: AreaWord| matches!(w.way, Way::Center | Way::All);
        if computed && a != b && [a, b].contains(&ALL) && !(free(a) && free(b)) {
            let mut w = if a == ALL { b } else { a };
            if w.axis == AreaAxis::Any {
                w.axis = if a == ALL { AreaAxis::Inline } else { AreaAxis::Block };
            }
            return w.text(false);
        }
        let (first, second) = (a.text(computed), b.text(computed));
        match () {
            _ if first == second => first,
            _ if b == ALL && a.sure() => first,
            _ if a == ALL && b.sure() => second,
            _ => format!("{first} {second}"),
        }
    }

    /// Which of the three columns and rows it is on, the first and the last, in a containing
    /// block with the lines `around`, for a box with the lines `own`.
    pub fn tracks(&self, around: (WritingMode, Direction), own: (WritingMode, Direction)) -> [(u8, u8); 2] {
        let mut out = [(0, 2); 2];
        for (i, w) in self.0.into_iter().enumerate() {
            let (mode, direction) = if w.own { own } else { around };
            // The axis of each word, by itself or its place.
            let y = match w.axis {
                AreaAxis::X => false,
                AreaAxis::Y => true,
                AreaAxis::Block => !mode.is_vertical(),
                AreaAxis::Inline => mode.is_vertical(),
                AreaAxis::Any => match self.0[1 - i].axis {
                    AreaAxis::X => true,
                    AreaAxis::Y => false,
                    _ => (i == 0) != around_vertical(self.0[1 - i], w, around, own),
                },
            };
            // (1 is the right, 3 the left.)
            let low = |start: bool| {
                let inline = y == mode.is_vertical();
                let side = crate::properties::side_of(mode, direction, inline, start);
                matches!(side, 0 | 3)
            };
            let low = match w.way {
                Way::Low => true,
                Way::High => false,
                Way::Start => low(true),
                Way::End => low(false),
                Way::Center => {
                    out[usize::from(y)] = (1, 1);
                    continue;
                }
                Way::All => {
                    out[usize::from(y)] = (0, 2);
                    continue;
                }
            };
            out[usize::from(y)] = match (low, w.span) {
                (true, false) => (0, 0),
                (true, true) => (0, 1),
                (false, false) => (2, 2),
                (false, true) => (1, 2),
            };
        }
        out
    }
}

/// Whether the block axis the words are for is the horizontal one.
fn around_vertical(other: AreaWord, w: AreaWord, around: (WritingMode, Direction), own: (WritingMode, Direction)) -> bool {
    if other.own || w.own { own.0.is_vertical() } else { around.0.is_vertical() }
}

// --- Other ways to place it ---

/// The `@position-try` rules by the tree they are in (none: the document) and name.
pub type TryRules = std::collections::HashMap<(Option<NodeId>, String), Vec<Declaration>>;

pub(crate) fn try_rules(sheets: &[Stylesheet], scopes: &std::collections::HashMap<NodeId, crate::scoped::SheetList>, vp: Viewport) -> TryRules {
    let of = |tree, sheets: &[Stylesheet]| -> Vec<_> {
        let rules = sheets.iter().filter(|s| crate::applies(s, vp)).flat_map(|s| &s.position_try_rules);
        rules.map(|r| ((tree, r.name.clone()), r.declarations.clone())).collect()
    };
    scopes.iter().flat_map(|(&sr, l)| of(Some(sr), l)).chain(of(None, sheets)).collect()
}

/// How tactics turn what is around a box: which side each of the top, right, bottom and left
/// was, and whether its width and height change places.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Turn {
    pub from: [usize; 4],
    pub swap: bool,
}

impl Turn {
    pub const NONE: Turn = Turn { from: [0, 1, 2, 3], swap: false };

    fn of(tactics: &[Tactic], mode: WritingMode, direction: Direction) -> Turn {
        let side = |inline, start| crate::properties::side_of(mode, direction, inline, start);
        let (x, y) = ([0, 3, 2, 1], [2, 1, 0, 3]);
        let vertical = mode.is_vertical();
        let mut turn = Turn::NONE;
        for t in tactics {
            let (from, swap) = match t {
                Tactic::FlipX => (x, false),
                Tactic::FlipY => (y, false),
                Tactic::FlipBlock => (if vertical { x } else { y }, false),
                Tactic::FlipInline => (if vertical { y } else { x }, false),
                Tactic::FlipStart => {
                    let mut from = [0; 4];
                    for start in [true, false] {
                        from[side(false, start)] = side(true, start);
                        from[side(true, start)] = side(false, start);
                    }
                    (from, true)
                }
            };
            turn = Turn { from: from.map(|i| turn.from[i]), swap: turn.swap != swap };
        }
        turn
    }

    /// Where the side `i` goes.
    fn to(&self, i: usize) -> usize {
        self.from.iter().position(|f| *f == i).expect("all four are there")
    }

    /// Whether the start and the end of the axis `y` change places.
    fn mirrors(&self, y: bool) -> bool {
        // (The top or the left is the bottom or the right now.)
        matches!(self.from[if y { 0 } else { 3 }], 1 | 2)
    }

    /// The columns and rows of a `position-area`, turned.
    pub fn tracks(&self, t: [(u8, u8); 2]) -> [(u8, u8); 2] {
        [false, true].map(|y| {
            let (a, b) = t[usize::from(y != self.swap)];
            if self.mirrors(y) { (2 - b, 2 - a) } else { (a, b) }
        })
    }
}

/// What an `anchor()` is asked for: the function, and the physical longhand it is in.
pub type Ask<'a> = dyn FnMut(&AnchorFn, &'static str) -> Option<f32> + 'a;

impl crate::StyledTree {
    pub fn try_rules(&self) -> &std::rc::Rc<TryRules> {
        &self.try_rules
    }

    fn placing(&self, doc: &Document) -> (f32, Viewport, std::collections::HashMap<String, crate::CounterStyleData>) {
        (doc.children(doc.root()).into_iter().find_map(|n| self.get(n)).map_or(16.0, |s| s.font_size), self.viewport.unwrap_or_default(), Default::default())
    }

    /// The style of a box when it is placed by `option`, and how it turns a `position-area`.
    /// `None`: there is no such rule.
    /// `tree`: the one the names of its `position-try-fallbacks` are of.
    pub fn placed_by(&self, doc: &Document, tree: Option<NodeId>, style: &ComputedStyle, option: &TryOption) -> Option<(ComputedStyle, Turn)> {
        let mut out = style.clone();
        let tactics = match option {
            TryOption::Area(area) => {
                data(&mut out).area = Some(*area);
                return Some((out, Turn::NONE));
            }
            TryOption::Rule(name, tactics) => {
                if !name.is_empty() {
                    let (rem, viewport, counter_styles) = self.placing(doc);
                    let ctx = EmContext { parent_font_size: style.font_size, root_font_size: rem, viewport, counter_styles: &counter_styles };
                    // (That of the tree or the nearest one around it.)
                    let around = |t: &Option<NodeId>| t.map(|sr| doc.parent(sr).and_then(|host| doc.enclosing_shadow_root(host)));
                    let rule = std::iter::successors(Some(tree), around).find_map(|t| self.try_rules.get(&(t, name.clone())))?;
                    // shortcut: a shorthand with one longhand that is held sets none; apply the
                    // others when a page has one.
                    let held = style.anchor.iter().flat_map(|a| &a.held);
                    let held: Vec<&str> = held.flat_map(|h| crate::shorthands::longhands(h).unwrap_or(&[]).iter().copied().chain([h.as_str()])).collect();
                    let free = |n: &str| !held.contains(&n) && !crate::shorthands::longhands(n).unwrap_or(&[]).iter().any(|n| held.contains(n));
                    for decl in rule.iter().filter(|d| free(&d.name)) {
                        crate::cascade::apply_over(&mut out, decl, ctx);
                    }
                }
                tactics
            }
        };
        let turn = Turn::of(tactics, style.writing_mode, style.direction);
        turned(&mut out, turn);
        Some((out, turn))
    }

    /// `style` with what each of its functions stands for, as `ask` has it; a declaration
    /// without that is as if it were not there.
    pub fn with_anchors(&self, doc: &Document, style: &ComputedStyle, ask: &mut Ask) -> ComputedStyle {
        let mut out = style.clone();
        let Some(a) = out.anchor.as_mut() else { return out };
        let pending = std::mem::take(&mut a.pending);
        let (rem, viewport, counter_styles) = self.placing(doc);
        let ctx = EmContext { parent_font_size: style.font_size, root_font_size: rem, viewport, counter_styles: &counter_styles };
        replace(&mut out, pending, ctx, ask);
        out
    }
}

/// `value` of the longhand `name` without the functions.
fn resolved(value: &str, name: &'static str, ask: &mut Ask) -> Option<String> {
    replace_anchors(value, &mut |f| match ask(f, name) {
        Some(px) => Some(format!("{px}px")),
        None => resolved(f.or.as_ref()?, name, ask),
    })
}

fn side_slot<'a>(s: &'a mut ComputedStyle, kind: usize, i: usize) -> &'a mut Length {
    match (kind, i) {
        (0, 0) => &mut s.top,
        (0, 1) => &mut s.right,
        (0, 2) => &mut s.bottom,
        (0, _) => &mut s.left,
        (_, 0) => &mut s.margin_top,
        (_, 1) => &mut s.margin_right,
        (_, 2) => &mut s.margin_bottom,
        _ => &mut s.margin_left,
    }
}

/// `style` after the tactics that `turn` stands for.
fn turned(style: &mut ComputedStyle, turn: Turn) {
    if turn == Turn::NONE {
        return;
    }
    for kind in 0..2 {
        let was = [0, 1, 2, 3].map(|i| side_slot(style, kind, i).clone());
        for (i, from) in turn.from.into_iter().enumerate() {
            *side_slot(style, kind, i) = was[from].clone();
        }
    }
    if turn.swap {
        std::mem::swap(&mut style.width, &mut style.height);
        std::mem::swap(&mut style.min_width, &mut style.min_height);
        std::mem::swap(&mut style.max_width, &mut style.max_height);
        std::mem::swap(&mut style.align_self, &mut style.justify_self);
        std::mem::swap(&mut style.align_self_safe, &mut style.justify_self_safe);
        // (`left` and `right` are only for `justify-self`.)
        let (left, right) = match style.direction {
            Direction::Rtl => (AlignSelf::End, AlignSelf::Start),
            _ => (AlignSelf::Start, AlignSelf::End),
        };
        style.align_self = match style.align_self {
            AlignSelf::Left => left,
            AlignSelf::Right => right,
            other => other,
        };
    }
    // The axis that `justify-self` is on.
    let inline = style.writing_mode.is_vertical();
    for (slot, y) in [(&mut style.justify_self, inline), (&mut style.align_self, !inline)] {
        if turn.mirrors(y) {
            *slot = match *slot {
                AlignSelf::Start => AlignSelf::End,
                AlignSelf::End => AlignSelf::Start,
                AlignSelf::SelfStart => AlignSelf::SelfEnd,
                AlignSelf::SelfEnd => AlignSelf::SelfStart,
                AlignSelf::FlexStart => AlignSelf::FlexEnd,
                AlignSelf::FlexEnd => AlignSelf::FlexStart,
                AlignSelf::Left => AlignSelf::Right,
                AlignSelf::Right => AlignSelf::Left,
                other => other,
            };
        }
    }
    let Some(a) = style.anchor.as_mut() else { return };
    for (name, value) in &mut a.pending {
        for sides in SIDES {
            if let Some(i) = sides.iter().position(|n| n == name) {
                *name = sides[turn.to(i)];
                break;
            }
        }
        if turn.swap {
            if let Some(both) = SIZES.iter().find(|s| s.contains(name)) {
                *name = both[usize::from(*name == both[0])];
            }
        }
        *value = turned_text(value, turn, name).unwrap_or_default();
    }
}

/// `value`, in the longhand `name`, with its functions turned.
fn turned_text(value: &str, turn: Turn, name: &str) -> Option<String> {
    let y = ["top", "bottom"].contains(&name);
    replace_anchors(value, &mut |f| {
        let what = if f.size {
            match &*f.what {
                _ if !turn.swap => f.what.clone(),
                "width" => "height".into(),
                "height" => "width".into(),
                "block" => "inline".into(),
                "inline" => "block".into(),
                "self-block" => "self-inline".into(),
                "self-inline" => "self-block".into(),
                other => other.into(),
            }
        } else if let Some(i) = SIDES[0].iter().position(|s| *s == f.what) {
            SIDES[0][turn.to(i)].into()
        } else if turn.mirrors(y) {
            match &*f.what {
                "start" => "end".into(),
                "end" => "start".into(),
                "self-start" => "self-end".into(),
                "self-end" => "self-start".into(),
                "center" | "inside" | "outside" => f.what.clone(),
                percent => format!("calc(100% - {percent})"),
            }
        } else {
            f.what.clone()
        };
        let or = match &f.or {
            Some(or) => Some(turned_text(or, turn, name)?),
            None => None,
        };
        Some(AnchorFn { what, or, ..f.clone() }.to_string())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn areas_are_read_and_written() {
        let text = |v: &str, computed| PositionArea::parse(v).map(|a| a.text(computed));
        for (v, specified, computed) in [
            ("top left", "left top", "left top"),
            ("top", "top", "top"),
            ("center top", "center top", "center top"),
            ("left center", "left center", "left center"),
            ("start start", "start", "start"),
            ("inline-end block-start", "block-start inline-end", "start end"),
            ("inline-start", "inline-start", "inline-start"),
            ("self-block-end", "self-block-end", "self-block-end"),
            ("span-all span-all", "span-all", "span-all"),
            ("start span-all", "start span-all", "block-start"),
        ] {
            assert_eq!((text(v, false).as_deref(), text(v, true).as_deref()), (Some(specified), Some(computed)), "{v}");
        }
        for v in ["none", "top bottom", "top start", "self-block-start inline-end", "start self-end", "top left top"] {
            assert_eq!(text(v, false), None, "{v}");
        }
    }

    #[test]
    fn areas_have_columns_and_rows() {
        let ltr = (WritingMode::HorizontalTb, Direction::Ltr);
        let rl = (WritingMode::VerticalRl, Direction::Rtl);
        let of = |v: &str, around, own| PositionArea::parse(v).unwrap().tracks(around, own);
        assert_eq!(of("top", ltr, ltr), [(0, 2), (0, 0)]);
        assert_eq!(of("span-bottom center", ltr, ltr), [(1, 1), (1, 2)]);
        assert_eq!(of("start end", ltr, ltr), [(2, 2), (0, 0)]);
        // The block axis goes to the left, the inline one up.
        assert_eq!(of("start end", rl, ltr), [(2, 2), (0, 0)]);
        assert_eq!(of("start end", ltr, rl), [(2, 2), (0, 0)]);
        assert_eq!(of("self-start span-self-end", ltr, rl), [(2, 2), (0, 1)]);
        let turn = Turn::of(&[Tactic::FlipBlock], ltr.0, ltr.1);
        assert_eq!(turn.tracks(of("top left", ltr, ltr)), [(0, 0), (2, 2)]);
        let turn = Turn::of(&[Tactic::FlipStart], ltr.0, ltr.1);
        assert_eq!(turn.tracks(of("top span-right", ltr, ltr)), [(0, 0), (1, 2)]);
        let both = Turn::of(&[Tactic::FlipBlock, Tactic::FlipStart], ltr.0, ltr.1);
        assert_eq!(both.from, [3, 2, 1, 0].map(|i| [2, 1, 0, 3][i]));
    }
}
