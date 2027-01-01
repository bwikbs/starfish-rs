//! Declaration → typed field application (§5). Reuses M2's typed components.

use std::cell::RefCell;
use std::collections::HashMap;

use starfish_css::{parse_component_values, Component, Declaration, Rgba};
use starfish_dom::{Document, NodeId};

use crate::space::{SpaceFn, TransformBox}; // E148-M1
use crate::grid;
use crate::computed::{ShapeCmd, ShapeControl, ShapeFrom, ShapeKind}; // E138-M4
use crate::computed::{
    ContentSize, FitTolerance, LanesDirection, AlignItems, AlignSelf, AnchorData, AnchorDim, AnchorSide, AnchorSideKw, AnchorSizeRef, AreaBand, PositionArea, AnimDirection, AnimFillMode, Animation, BackgroundLayer, BackgroundLists, BgAttachment,
    BgGeometryBox, Break,
    BgImage,
    BgRepeat, BgSize, BgSizeAxis, BlendMode, BorderCollapse, BorderImage, BorderImageRepeat,
    BorderImageSlice, BorderImageWidth,
    BorderStyle, BoxShadow, BoxSizing, VerticalAlign,
    CaptionSide, Corners,
    Clear, ClipGeometryBox, ClipRadius, ClipShape, ShapeOutside, ComputedStyle, ContainerType, Content,
    ContentVisibility, Direction, Display, Easing, EmphasisMark, EmphasisShape,
    FilterFn, FlexDirection, FlexWrap, Float, FontKerning, FontStyle, FontVariantCaps,
    FontVariantLigatures, FontVariantNumeric, Hyphens, ImageRendering, IndividualTransform, Isolation, JumpTerm, JustifyContent, Length,
    LengthPct, LineHeight,
    ListStylePosition, ListStyleType, MaskComposite, MaskLists, MaskMode,
    MaskSpec, ObjectFit, OffsetAnchor, OffsetPath, OffsetPathValue, OffsetRotate,
    Overflow, OverflowWrap, PointerEvents, Position, ScrollbarGutter, ScrollbarWidth, TabSize, TextAlign,
    TextDecorationLine, TextDecorationStyle, UnderlinePosition,
    TableLayout, TextJustify, TextOrientation, TextOverflow, TextShadow, TextTransform,     TextWrap, TransformFn, Transition, TransitionProp, UnicodeBidi, Visibility, WhiteSpace, WordBreak, LineBreak,
    TextSpacingTrim, EAST_ASIAN, // E140-M2
    WritingMode, CURSOR_KEYWORDS, USER_SELECT_KEYWORDS, // E107-M5
};
// E149-M2
use crate::computed::{FONT_SLANT, FONT_STRETCH, NO_OBLIQUE, NO_OPTICAL_SIZE};
use crate::computed::{NO_BOLD, NO_SMALL_CAPS, SIZE_ADJUST};
use crate::counters::{parse_counter_args, parse_counters_args, CounterState, QuoteOp};
use crate::Viewport;

const TRANSPARENT: Rgba = Rgba {
    r: 0,
    g: 0,
    b: 0,
    a: 0,
};

/// Per-element resolution context for `em`/`rem`/viewport units.
#[derive(Clone, Copy)]
pub(crate) struct EmContext<'a> {
    /// Parent's computed font-size (basis for `em` on `font-size`).
    pub parent_font_size: f32,
    /// Root element's computed font-size (basis for `rem`).
    pub root_font_size: f32,
    /// Render viewport (basis for `vw`/`vh`/`vmin`/`vmax`) (E13-M3).
    pub viewport: crate::Viewport,
    // E42-M3: the registered `@counter-style` map (name → resolved data) for the
    // whole document, so a `list-style-type: <name>` can resolve a custom style.
    // A borrowed empty map on pages without `@counter-style` (byte-identical).
    pub counter_styles: &'a HashMap<String, crate::CounterStyleData>,
}

/// Resolve a `content` declaration's value to a [`Content`], given the
/// originating element so `attr()` can look up an attribute (E7-M2). Grammar:
/// `none`/`normal` → no box; `<string>+` / `attr(name)` / their concatenation →
/// `Text`; any unsupported component (counter/url/quote/…) → `None` (no box).
/// E120-M3: `quote` gives the mark of a quote keyword among other values.
pub(crate) fn resolve_content(
    doc: &Document,
    element: NodeId,
    decl: &Declaration,
    counters: &CounterState,
    quote: &mut dyn FnMut(QuoteOp) -> String,
) -> Content {
    let comps = &decl.value.components;
    let end = alt_at(comps).unwrap_or(comps.len());
    content_of(doc, element, &comps[..end], counters, quote)
}

/// E105-M5: the alternative text of `content: <what is shown> / <alternative>`
/// (css-content-3), which is what the accessibility tree has instead.
pub(crate) fn resolve_content_alt(
    doc: &Document,
    element: NodeId,
    decl: &Declaration,
    counters: &CounterState,
) -> Option<Box<str>> {
    let comps = &decl.value.components;
    let mut quote = |_| String::new();
    match content_of(
        doc,
        element,
        &comps[alt_at(comps)? + 1..],
        counters,
        &mut quote,
    ) {
        Content::Text(s) => Some(s.into()),
        _ => None,
    }
}

fn alt_at(comps: &[Component]) -> Option<usize> {
    comps.iter().position(|c| matches!(c, Component::Raw(r) if r == "/"))
}

fn content_of(
    doc: &Document,
    element: NodeId,
    comps: &[Component],
    counters: &CounterState,
    quote: &mut dyn FnMut(QuoteOp) -> String,
) -> Content {
    if comps.len() == 1 {
        if let Component::Keyword(k) = &comps[0] {
            if k.eq_ignore_ascii_case("none") {
                return Content::None;
            }
            if k.eq_ignore_ascii_case("normal") {
                return Content::Normal;
            }
            // E53-M3: the quote keywords. Resolution to the actual mark (which
            // needs the live quote depth + the element's `quotes`) happens in the
            // caller; here we only classify.
            if k.eq_ignore_ascii_case("open-quote") {
                return Content::OpenQuote;
            }
            if k.eq_ignore_ascii_case("close-quote") {
                return Content::CloseQuote;
            }
            if k.eq_ignore_ascii_case("no-open-quote") {
                return Content::NoOpenQuote;
            }
            if k.eq_ignore_ascii_case("no-close-quote") {
                return Content::NoCloseQuote;
            }
        }
        // E53-M2: a lone `url(...)` → an image replaced pseudo.
        if let Some(url) = image_url(&comps[0]) {
            return Content::Url(url);
        }
    }
    let mut out = String::new();
    for c in comps {
        match c {
            Component::Str(s) => out.push_str(s),
            Component::Keyword(k) if QuoteOp::of(k).is_some() => {
                out.push_str(&quote(QuoteOp::of(k).unwrap())); // E120-M3
            }
            Component::Function { name, raw_args } if name == "attr" => {
                // Bare `attr(name)`; strip a stray quote pair. A typed/fallback
                // form (`attr(x px, 0)`) degrades to an empty value (§6).
                let attr_name = raw_args.trim().trim_matches('"').trim();
                let v = doc
                    .get_attribute(element, &attr_name.to_ascii_lowercase())
                    .unwrap_or("");
                out.push_str(v);
            }
            // CSS counters (E16-M1): `counter(name[, style])`.
            Component::Function { name, raw_args } if name == "counter" => {
                let (n, sty) = parse_counter_args(raw_args);
                let arg = raw_args.split_once(',').map(|a| a.1); // E108-M6
                out.push_str(&crate::counters::format_in(counters.value(&n), arg, sty));
            }
            // `counters(name, "sep"[, style])`: join the whole nesting stack.
            Component::Function { name, raw_args } if name == "counters" => {
                let (n, sep, sty) = parse_counters_args(raw_args);
                let arg = raw_args.splitn(3, ',').nth(2); // E108-M6
                let joined = counters
                    .stack(&n)
                    .iter()
                    .map(|&v| crate::counters::format_in(v, arg, sty))
                    .collect::<Vec<_>>()
                    .join(&sep);
                out.push_str(&joined);
            }
            // E53-M2: a `url(...)` interleaved with text/counter/attr. MVP only
            // carries one payload to layout, so the text parts still render in
            // order while the url image is dropped (mixed string+url is limited).
            Component::Function { name, .. } if name.eq_ignore_ascii_case("url") => {}
            // Unsupported component anywhere → don't generate a box.
            _ => return Content::None,
        }
    }
    Content::Text(out)
}

/// Substitute every `attr(name <type>?, fallback?)` in `decl`'s value with the
/// concrete value read from `element`'s attributes (E24-M3), returning a new
/// owned declaration. Returns `None` when there is no `attr()` to expand (the
/// common, byte-identical path — the caller keeps borrowing the original).
///
/// The `content` property is NOT routed through here; it keeps its own
/// string-only `attr()` handling in [`resolve_content`].
pub(crate) fn substitute_attr_decl(
    decl: &Declaration,
    doc: &Document,
    element: NodeId,
) -> Option<Declaration> {
    let comps = &decl.value.components;
    let has_attr = comps.iter().any(
        |c| matches!(c, Component::Function { name, .. } if name.eq_ignore_ascii_case("attr")),
    );
    if !has_attr {
        return None;
    }
    let new_comps = comps
        .iter()
        .map(|c| match c {
            Component::Function { name, raw_args } if name.eq_ignore_ascii_case("attr") => {
                resolve_attr_component(raw_args, doc, element)
            }
            other => other.clone(),
        })
        .collect();
    Some(Declaration {
        name: decl.name.clone(),
        value: starfish_css::Value {
            raw: decl.value.raw.clone(),
            components: new_comps,
        },
        important: decl.important,
    })
}

/// Resolve one `attr(name <type>?, fallback?)` to a concrete component. The
/// attribute value is typed per the optional unit/keyword; on a missing or
/// unparseable attribute the fallback (or the type's default — 0 / empty) wins.
fn resolve_attr_component(raw_args: &str, doc: &Document, element: NodeId) -> Component {
    let (head, fallback) = match split_first_top_comma(raw_args) {
        Some(fb) => (&raw_args[..raw_args.len() - fb.len() - 1], Some(fb.trim())),
        None => (raw_args, None),
    };
    let mut it = head.split_whitespace();
    let name = it.next().unwrap_or("").trim_matches('"');
    let ty = it.next().map(|s| s.to_ascii_lowercase());
    let ty = ty.as_deref();

    if let Some(val) = doc.get_attribute(element, &name.to_ascii_lowercase()) {
        if let Some(c) = typed_attr_component(val.trim(), ty) {
            return c;
        }
    }
    if let Some(fb) = fallback {
        if !fb.is_empty() {
            if let Some(c) = starfish_css::parse_component_values(fb).into_iter().next() {
                return c;
            }
        }
    }
    attr_default_component(ty)
}

/// Type an attribute's string value by the `attr()` type token. `None` if the
/// value can't be parsed for a numeric type (caller then uses the fallback).
fn typed_attr_component(val: &str, ty: Option<&str>) -> Option<Component> {
    match ty {
        None | Some("string") => Some(Component::Str(val.to_string())),
        Some("number") | Some("integer") => val.parse::<f32>().ok().map(Component::Number),
        Some(unit) => val.parse::<f32>().ok().map(|value| Component::Dimension {
            value,
            unit: unit.to_string(),
        }),
    }
}

/// The `attr()` missing-value default for a type: 0 for numeric/dimension,
/// empty string otherwise.
fn attr_default_component(ty: Option<&str>) -> Component {
    match ty {
        None | Some("string") => Component::Str(String::new()),
        Some("number") | Some("integer") => Component::Number(0.0),
        Some(unit) => Component::Dimension {
            value: 0.0,
            unit: unit.to_string(),
        },
    }
}

/// Whether the engine "supports" `decl`, for `@supports` evaluation (E24-M2).
/// Custom properties (`--*`) are supported iff non-empty; a value containing
/// `var()` is assumed supported (it can't be validated without an element).
/// Everything else uses a change-detection probe: apply the declaration onto a
/// fresh initial style and see whether anything changed.
///
/// KNOWN LIMITATION: a supported value that equals the initial value (e.g.
/// `display: inline`) reads as unsupported — acceptable for this milestone.
pub(crate) fn declaration_supported(decl: &Declaration, vp: Viewport) -> bool {
    if decl.name.starts_with("--") {
        return !decl.value.raw.is_empty();
    }
    if has_var(&decl.value.components) {
        return true;
    }
    let before = ComputedStyle::initial();
    // E84-M3: a CSS-wide keyword is valid for every property in the table.
    if css_wide_keyword(decl).is_some() {
        return copy_property(&mut before.clone(), &before, &decl.name);
    }
    // E121-M1: as `CSS.supports` judges it, so that an initial value
    // (`margin: 0`) is supported too; the probe below only when it can't tell.
    // Remembered: every restyle evaluates each `@supports` again.
    thread_local! {
        static VALID: RefCell<HashMap<(String, String), Option<bool>>> = RefCell::default();
    }
    let key = (decl.name.clone(), decl.value.raw.clone());
    let valid = VALID.with(|m| {
        *m.borrow_mut()
            .entry(key)
            .or_insert_with_key(|(n, v)| declaration_valid(n, v))
    });
    if let Some(valid) = valid {
        return valid;
    }
    let mut probe = before.clone();
    let no_counter_styles = HashMap::new();
    let ctx = EmContext {
        parent_font_size: 16.0,
        root_font_size: 16.0,
        viewport: vp,
        counter_styles: &no_counter_styles,
    };
    // NOTE: apply_declaration's bool return is border-color-specific — the
    // probe compares whole styles instead.
    apply_declaration(&mut probe, decl, ctx, &Default::default());
    probe.kept = None; // E200-M1: keeping a value is no support of it
    probe != before
}

/// E107-M7: whether `name: value` is a valid declaration, for `el.style` and
/// `CSS.supports`. `None` when the engine can't tell: an unknown name, a
/// shorthand or list longhand outside the `copy_property` table whose value
/// changes nothing, or a `var()` value.
///
/// A probe applies the declaration onto the initial style and onto a
/// perturbed one (`PERTURBED`, every listed longhand non-initial): a valid
/// value changes at least one of them; an ignored (invalid) one neither.
// shortcut: a value the cascade ignores because the engine doesn't support
// it (not because it is invalid) reads as invalid; and longhands missing
// from `PERTURBED` stay lenient (`None`) — extend the list when a test needs it.
pub fn declaration_valid(name: &str, value: &str) -> Option<bool> {
    // E126-M2: closed by the end (an unclosed `url(` would take a `}` in).
    let sheet = starfish_css::parse_stylesheet(&format!("*{{{name}:{value}"));
    let Some(decl) = sheet.rules.into_iter().flat_map(|r| r.declarations).next() else {
        return Some(false); // the declaration itself doesn't parse
    };
    if decl.name.starts_with("--") || css_wide_keyword(&decl).is_some() {
        return Some(true);
    }
    if has_var(&decl.value.components) {
        return None;
    }
    if let Some(valid) = crate::grammar::check(&decl.name, &decl.value.raw) {
        return Some(valid); // E113-M1
    }
    let initial = ComputedStyle::initial();
    let perturbed = perturbed_style();
    let changes = |base: &ComputedStyle| {
        let mut probe = base.clone();
        let no_counter_styles = HashMap::new();
        let ctx = EmContext {
            parent_font_size: 16.0,
            root_font_size: 16.0,
            viewport: Viewport::from_width(800.0),
            counter_styles: &no_counter_styles,
        };
        apply_declaration(&mut probe, &decl, ctx, &Default::default());
        probe.kept.clone_from(&base.kept); // E200-M1
        probe != *base
    };
    if changes(&initial) || changes(&perturbed) {
        return Some(true);
    }
    // E98-M6: a valid value the cascade doesn't apply stays undecided rather
    // than invalid: a sizing keyword, a string, or a
    // single length math function (`calc(40% + 5px)`). Anything else — extra
    // components, a malformed or mistyped function — is still probed.
    let v = value.trim().to_ascii_lowercase();
    let sizing = name.ends_with("width") || name.ends_with("height") || name == "flex-basis";
    let keyword = match v.as_str() {
        "stretch" => sizing,
        _ => false,
    };
    let strings = name != "grid-template-areas"; // which reads them all
    let quoted = |q: char| strings && v.len() >= 2 && v.starts_with(q) && v.ends_with(q);
    let math = v.find('(').is_some_and(|i| {
        let name = &v[..i];
        v.ends_with(')')
            && crate::calc::is_math_fn(name)
            && crate::calc::eval_math_fn(
                name,
                &v[i + 1..v.len() - 1],
                16.0,
                16.0,
                Viewport::default(),
            )
            .is_some()
    });
    if keyword || quoted('"') || quoted('\'') || math {
        return None;
    }
    // Only a longhand that `PERTURBED` moves off its initial value can be
    // judged invalid: a valid value would have changed one of the probes.
    let mut moved = initial.clone();
    let judged = copy_property(&mut moved, &perturbed, &decl.name) && moved != initial;
    judged.then_some(false)
}

/// E107-M7: non-initial values for the longhands `declaration_valid` judges.
/// E108-M6: and those of `clip-path` to `clip`, which `el.style` took whatever.
const PERTURBED: &str = "display:block;position:absolute;float:left;clear:both;\
    visibility:hidden;overflow-x:hidden;overflow-y:hidden;z-index:7;opacity:.5;\
    width:7px;height:7px;min-width:7px;min-height:7px;max-width:7px;max-height:7px;\
    margin-top:7px;margin-right:7px;margin-bottom:7px;margin-left:7px;\
    padding-top:7px;padding-right:7px;padding-bottom:7px;padding-left:7px;\
    top:7px;right:7px;bottom:7px;left:7px;box-sizing:border-box;\
    border-top-width:7px;border-right-width:7px;border-bottom-width:7px;border-left-width:7px;\
    border-top-style:solid;border-right-style:solid;border-bottom-style:solid;border-left-style:solid;\
    line-height:7px;letter-spacing:7px;word-spacing:7px;white-space:pre;text-align:right;\
    text-indent:7px;vertical-align:top;font-size:7px;font-weight:700;font-style:italic;\
    text-transform:uppercase;text-shadow:1px 1px red;box-shadow:1px 1px red;\
    transform:rotate(7deg);transform-origin:7px 7px;flex-grow:7;flex-shrink:7;flex-basis:7px;\
    flex-direction:column;flex-wrap:wrap;order:7;row-gap:7px;column-gap:7px;\
    justify-content:center;align-items:center;align-self:center;align-content:center;\
    color:red;background-color:red;cursor:pointer;user-select:none;touch-action:none;\
    text-overflow:ellipsis;word-break:break-all;overflow-wrap:anywhere;tab-size:7;\
    border-collapse:collapse;table-layout:fixed;caption-side:bottom;empty-cells:hide;\
    fit-tolerance:9px;grid-lanes-direction:row fill-reverse;grid-lanes-pack:dense;\
    grid-template-areas:\"a\";aspect-ratio:7;object-fit:cover;object-position:7px;object-view-box:inset(7px);image-rendering:pixelated;isolation:isolate;mix-blend-mode:multiply;\
    clip-path:circle(7px);outline-width:7px;outline-style:solid;outline-offset:7px;\
    border-image-outset:7px;border-image-width:7px;border-image-repeat:round;border-image-source:url(x);\
    text-wrap-mode:nowrap;text-wrap-style:balance;font-kerning:none;\
    font-variation-settings:'wght' 7;font-feature-settings:'liga' 0;font-stretch:50%;\
    font-optical-sizing:none;font-synthesis:none;\
    text-spacing-trim:space-all;font-variant-east-asian:ruby;clip:rect(1px,2px,3px,4px);\
    overflow-clip-margin:7px;break-before:column;break-after:column;break-inside:avoid;\
    orphans:7;widows:7;\
    direction:rtl"; // E141-M2

fn perturbed_style() -> ComputedStyle {
    thread_local! {
        static P: ComputedStyle = {
            let mut s = ComputedStyle::initial();
            let sheet = starfish_css::parse_stylesheet(&format!("*{{{PERTURBED}}}"));
            let no_counter_styles = HashMap::new();
            for d in sheet.rules.iter().flat_map(|r| &r.declarations) {
                let ctx = EmContext {
                    parent_font_size: 16.0,
                    root_font_size: 16.0,
                    viewport: Viewport::from_width(800.0),
                    counter_styles: &no_counter_styles,
                };
                apply_declaration(&mut s, d, ctx, &Default::default());
            }
            s
        };
    }
    P.with(|p| p.clone())
}

/// Whether `c` may have a length in `ch`, `ex`, or E218-M4 `cap`, `ic`, `lh` or one of the root.
pub(crate) fn in_font_units(c: &Component) -> bool {
    let within = |s: &str| {
        s.as_bytes().windows(2).any(|w| [b"ch", b"ex", b"lh", b"ic", b"ca"].iter().any(|u| w.eq_ignore_ascii_case(*u)))
    };
    match c {
        Component::Dimension { unit, .. } => unit.len() <= 4 && within(unit),
        Component::Function { raw_args: s, .. } | Component::Raw(s) => within(s),
        _ => false,
    }
}

/// E218-M4: whether the property `name` sets how high a line is.
pub(crate) fn lines(name: &str) -> bool {
    matches!(name, "line-height" | "font-size" | "font")
}

/// Apply one declaration onto `style`. Returns `true` if it explicitly set the
/// border color (so the cascade can keep currentColor otherwise). Unknown
/// properties / unparseable values are ignored (lenient, never panics).
pub(crate) fn apply_declaration(
    style: &mut ComputedStyle,
    decl: &Declaration,
    ctx: EmContext<'_>,
    custom: &crate::custom::Values,
) -> bool {
    // var() substitution (E13-M2). Only clone+substitute when a `var()` is
    // actually present, so non-var declarations stay on the byte-identical
    // fast path (the original components are borrowed). An unresolved var with
    // no fallback (or a cycle) makes the whole declaration invalid → skip.
    let substituted;
    let comps: &[Component] = if has_var(&decl.value.components) {
        match substitute_vars(&decl.value.components, custom, &mut Vec::new()) {
            Some(v) => {
                substituted = v;
                &substituted
            }
            None => return false,
        }
    } else {
        &decl.value.components
    };
    let with_color;
    let schemed = resolve_scheme(comps, style.dark, &decl.name); // E149-M5
    let comps = schemed.as_deref().unwrap_or(comps);
    let unresolved = comps; // E214-M1
    // E216-M2: what a child inherits is `currentcolor`, too (CSS Color 4 §4.4).
    let bare = |c: &Component| matches!(c, Component::Keyword(k) if k.eq_ignore_ascii_case("currentcolor"));
    let own_color = decl.name.starts_with("text-") && comps.iter().any(bare);
    let comps = match resolve_current_color(comps, style.color) {
        Some(v) => {
            with_color = v;
            &with_color
        }
        None => comps,
    };
    let with_numbers; // E108-M7
    let number = |c: &Component| match c {
        Component::Function { name, raw_args } if crate::calc::is_math_fn(name) => {
            // (E200-M2: `sign(20rem - 20px)` is a number of lengths.)
            let (em, rem) = (style.font_size, ctx.root_font_size);
            crate::calc::eval_number(name, raw_args, em, rem, ctx.viewport).map(Component::Number)
        }
        _ => None,
    };
    let comps = if comps.iter().any(|c| number(c).is_some()) {
        with_numbers = comps.iter().map(|c| number(c).unwrap_or_else(|| c.clone())).collect::<Vec<_>>();
        &with_numbers
    } else {
        comps
    };
    // `em` on non-font-size lengths resolves against this element's own,
    // already-applied font-size (font-size is applied first; see cascade).
    let em_basis = style.font_size;
    let rem = ctx.root_font_size;
    // E108-M4
    // shortcut: those of a `font-size` are the parent's, not of a family set
    // before it; tell the two apart when a page sets both like that.
    let mut ctx = ctx;
    if comps.iter().any(in_font_units) {
        // E218-M4: (in what makes the height of a line, those of the parent: `apply_cascaded`.)
        let lh = match lines(&decl.name) {
            true => ctx.viewport.font.lh,
            false => crate::line_px(style, ctx.viewport.line.unwrap_or(style.line_height)),
        };
        let own = crate::font_units(style);
        let root = ctx.viewport.root.unwrap_or_else(|| crate::RootUnits::of(own, style.font_size, lh));
        ctx.viewport.font = crate::FontUnits { lh, root, ..own };
    }
    let vp = ctx.viewport;
    let u = grid::Units { em: em_basis, rem, vp }; // E108-M7

    // E200-M1
    crate::kept::apply(style, &decl.name, comps, &|c| as_length(c, em_basis, rem, vp));

    // E214-M1
    if crate::gap_rules::is(&decl.name) {
        let current = style.color;
        let read = crate::gap_rules::Read {
            width: &|c| {
                let px = as_px_with(c, em_basis, rem, vp).or_else(|| border_width_keyword(c))?;
                Some(crate::cascade::line_width(px.max(0.0)))
            },
            length: &|c| as_length(c, em_basis, rem, vp),
            color: &|c| first_color(resolve_current_color(c, current).as_deref().unwrap_or(c)),
            style: &style_keyword,
        };
        crate::gap_rules::apply(style, &decl.name, &crate::serialize::components(unresolved), &read);
        return false;
    }

    // E87-M2: every `border[-side][-width|-style|-color]` property.
    if let Some((sides, part)) = border_sides(style, &decl.name) {
        return apply_border(style, &sides, part, comps, em_basis, rem, vp);
    }

    match decl.name.as_str() {
        "display" => {
            let item = matches!(comps, [Component::Keyword(k)] if k.eq_ignore_ascii_case("list-item"));
            // E125-M1: the legacy boxes, flex until the cascade ends.
            let webkit = match comps {
                [Component::Keyword(k)] => match k.to_ascii_lowercase().as_str() {
                    "-webkit-box" => Some(Display::Flex),
                    "-webkit-inline-box" => Some(Display::InlineFlex),
                    _ => None,
                },
                _ => None,
            };
            // E217-M1
            let words: Vec<_> = comps.iter().filter_map(|c| match c {
                Component::Keyword(k) => Some(k.to_ascii_lowercase()),
                _ => None,
            }).collect();
            let ruby = match &words.iter().map(String::as_str).collect::<Vec<_>>()[..] {
                ["block", "ruby"] | ["ruby", "block"] => Some((Display::Block, crate::RubyPart::Ruby)),
                ["inline", "ruby"] | ["ruby", "inline"] => Some((Display::Inline, crate::RubyPart::Ruby)),
                [one] => crate::RubyPart::NAMES.iter().find(|n| n.0 == *one).map(|n| (n.1, n.2)),
                _ => None,
            };
            let d = webkit.or(item.then_some(Display::Block)).or(ruby.map(|r| r.0));
            // E213-M1: a grid too for all but its layout.
            let lanes = |k: &str| match k.to_ascii_lowercase().as_str() {
                "grid-lanes" => Some("grid".to_string()),
                "inline-grid-lanes" => Some("inline-grid".to_string()),
                _ => None,
            };
            let is_lanes = |c: &Component| matches!(c, Component::Keyword(k) if lanes(k).is_some());
            let as_grid = || comps.iter().map(|c| match c {
                Component::Keyword(k) => Component::Keyword(lanes(k).unwrap_or_else(|| k.clone())),
                c => c.clone(),
            }).collect::<Vec<_>>();
            if let Some(d) = d.or_else(|| as_display(&as_grid())) {
                style.display = d;
                style.grid_lanes = matches!(d, Display::Grid | Display::InlineGrid) && comps.iter().any(is_lanes);
                style.list_item = item;
                style.ruby = ruby.map(|r| r.1);
                style.webkit_box = webkit.is_some();
            }
        }
        "width" => set_size(comps, em_basis, rem, vp, style, false),
        "height" => set_size(comps, em_basis, rem, vp, style, true),

        // box-sizing + min/max sizing (E13-M1).
        "box-sizing" => {
            if let Some(bs) = box_sizing_of(comps) {
                style.box_sizing = bs;
            }
        }
        "aspect-ratio" => {
            if let Some((ratio, auto)) = aspect_ratio_of(comps) {
                (style.aspect_ratio, style.aspect_ratio_auto) = (ratio, auto);
            }
        }
        // E122-M3: CSS Will Change 1 §3.
        "will-change" => {
            const CB: [&str; 9] = [
                "transform", "translate", "rotate", "scale", "perspective", "filter", "backdrop-filter",
                "offset-path", "contain",
            ];
            // E138-M1: Filter Effects 2 §3, "Backdrop Root".
            const ROOT: [&str; 8] = [
                "opacity", "filter", "backdrop-filter", "clip-path", "mask", "mask-image",
                "mask-border", "mix-blend-mode",
            ];
            let names = |list: &[&str]| {
                comps.iter().any(|c| match c {
                    Component::Keyword(k) => list.contains(&k.to_ascii_lowercase().as_str()),
                    _ => false,
                })
            };
            (style.will_change_cb, style.will_change_root) = (names(&CB), names(&ROOT));
        }
        "view-transition-name" => {
            style.view_transition_named =
                !matches!(comps, [Component::Keyword(k)] if k.eq_ignore_ascii_case("none"));
        }
        "vertical-align" => {
            if let Some(v) = vertical_align_of(comps, em_basis, rem, vp) {
                style.vertical_align = v;
            }
        }
        "min-width" => set_sizing(comps, em_basis, rem, vp, &mut style.min_width),
        "min-height" => set_sizing(comps, em_basis, rem, vp, &mut style.min_height),
        "max-width" => set_max_len(comps, em_basis, rem, vp, &mut style.max_width),
        "max-height" => set_max_len(comps, em_basis, rem, vp, &mut style.max_height),

        "margin-top" => set_len(comps, em_basis, rem, vp, &mut style.margin_top),
        "margin-right" => set_len(comps, em_basis, rem, vp, &mut style.margin_right),
        "margin-bottom" => set_len(comps, em_basis, rem, vp, &mut style.margin_bottom),
        "margin-left" => set_len(comps, em_basis, rem, vp, &mut style.margin_left),
        "margin" => {
            if let Some([t, r, b, l]) = shorthand_lengths(comps, em_basis, rem, vp, false) {
                style.margin_top = t;
                style.margin_right = r;
                style.margin_bottom = b;
                style.margin_left = l;
            }
        }

        "padding-top" => set_len(comps, em_basis, rem, vp, &mut style.padding_top),
        "padding-right" => set_len(comps, em_basis, rem, vp, &mut style.padding_right),
        "padding-bottom" => set_len(comps, em_basis, rem, vp, &mut style.padding_bottom),
        "padding-left" => set_len(comps, em_basis, rem, vp, &mut style.padding_left),
        "padding" => {
            if let Some([t, r, b, l]) = shorthand_lengths(comps, em_basis, rem, vp, true) {
                style.padding_top = t;
                style.padding_right = r;
                style.padding_bottom = b;
                style.padding_left = l;
            }
        }

        // E149-M5: what `light-dark()` is.
        "color-scheme" => {
            let value = components_text(comps);
            style.dark = dark_scheme(&value, vp.prefs, style.normal_dark).unwrap_or(style.dark);
        }
        "color" => {
            if let Some(c) = as_color(comps) {
                style.color = c;
            }
        }
        "background-color" => {
            if let Some(c) = first_color(comps) {
                style.background_color = c;
            }
        }
        "background-image" => {
            // E108-M9: one unusable image makes the declaration invalid.
            let usable = |g: &&[Component]| match g {
                [Component::Keyword(k)] => k.eq_ignore_ascii_case("none"),
                [Component::Function { name, raw_args }] => {
                    bg_image_from_function(name, raw_args, u).is_some()
                }
                _ => false,
            };
            if split_layers(comps).iter().all(usable) {
                style.background_layers = parse_bg_image_list(comps, u);
                lay_background(style);
            }
        }
        // E108-M7: kept, as the images may be declared after them.
        "background-size" => {
            let vals = parse_bg_size_list(comps, em_basis, rem, vp);
            set_background_list(style, |l| &mut l.size, vals);
        }
        "background-position" => {
            let vals = parse_bg_position_list(comps, em_basis, rem, vp);
            set_background_list(style, |l| &mut l.position, vals);
        }
        // E108-M9
        "background-position-x" | "background-position-y" => {
            let y = decl.name.ends_with('y');
            let one = |g: &&[Component]| {
                let sides = if y { ["top", "bottom"] } else { ["left", "right"] };
                let usable = |c: &Component| match c {
                    Component::Keyword(k) => sides.contains(&&*k.to_ascii_lowercase()) || k.eq_ignore_ascii_case("center"),
                    _ => comp_length_pct(c, em_basis, rem, vp).is_some(),
                };
                // `center`, so that an offset from a side has the place of three values.
                let mut all = g.to_vec();
                all.extend((g.len() == 2).then(|| Component::Keyword("center".into())));
                let (a, b) = parse_position(&all, em_basis, rem, vp).filter(|_| g.iter().all(usable))?;
                Some(if y && matches!(g, [Component::Keyword(_), ..]) { b } else { a })
            };
            let axes: Option<Vec<LengthPct>> = split_layers(comps).iter().map(one).collect();
            if let Some(axes) = axes {
                let initial = [(LengthPct::Percent(0.0), LengthPct::Percent(0.0))];
                let was = style.background_lists.as_ref().map_or(&[][..], |l| &l.position);
                let was = if was.is_empty() { &initial } else { was };
                let place = |i: usize| {
                    let (now, was) = (axes[i % axes.len()], was[i % was.len()]);
                    if y { (was.0, now) } else { (now, was.1) }
                };
                let vals = (0..axes.len().max(was.len())).map(place).collect();
                set_background_list(style, |l| &mut l.position, vals);
            }
        }
        "background-repeat" => {
            set_background_list(style, |l| &mut l.repeat, parse_bg_repeat_list(comps));
        }
        // E47-M1
        "background-origin" => {
            set_background_list(style, |l| &mut l.origin, parse_bg_box_list(comps));
        }
        // E47-M1 / E47-M2 (`-webkit-background-clip` alias, accepts `text`)
        "background-clip" => {
            let vals = parse_bg_box_list(comps);
            // The solid color uses the LAST clip value (applies even with no layers).
            if let Some(last) = vals.last() {
                style.background_color_clip = *last;
            }
            set_background_list(style, |l| &mut l.clip, vals);
        }
        // E47-M2
        "background-attachment" => {
            set_background_list(style, |l| &mut l.attachment, parse_bg_attachment_list(comps));
        }
        "background" => apply_background_shorthand(style, comps, em_basis, rem, vp),
        "border-radius" => {
            if let Some((r, pct, v)) = border_radius_shorthand(comps, em_basis, rem, vp) {
                style.border_radius = r;
                style.border_radius_pct = pct; // E92-M3
                style.border_radius_v = v; // E96-M5
            }
        }
        // E68-M1: border-image longhands. They compose into one boxed
        // `BorderImage`; an empty `source` simply won't paint.
        "border-image-source" => match comps {
            [Component::Keyword(k)] if k.eq_ignore_ascii_case("none") => {
                if let Some(bi) = style.border_image.as_mut() {
                    bi.source = None;
                }
            }
            _ => {
                if let Some(src) = parse_border_image_source(comps, u) {
                    border_image_mut(style).source = Some(src);
                }
            }
        },
        "border-image-slice" => {
            if let Some(s) = parse_border_image_slice(comps) {
                border_image_mut(style).slice = s;
            }
        }
        // E68-M2: border-image-repeat (1–2 keywords) + border-image-width
        // (1–4 edge-shorthand values).
        "border-image-repeat" => {
            if let Some(r) = parse_border_image_repeat(comps) {
                border_image_mut(style).repeat = r;
            }
        }
        "border-image-width" => {
            if let Some(w) = parse_border_image_width(comps, em_basis, rem, vp) {
                border_image_mut(style).width = w;
            }
        }
        // E68-M3: border-image-outset (1–4 edge-shorthand values; px or number,
        // both stored as px — see `BorderImage::outset` doc).
        "border-image-outset" => {
            if let Some(o) = parse_border_image_outset(comps, em_basis, rem, vp) {
                border_image_mut(style).outset = o;
            }
        }
        // E68-M3: the `border-image` shorthand. Sets source/slice/width/outset/
        // repeat; unspecified sub-properties reset to their initial values.
        "border-image" => {
            if let Some(bi) = parse_border_image_shorthand(comps, em_basis, rem, vp) {
                *border_image_mut(style) = bi;
            }
        }
        // E69-M1: CSS Motion Path. `offset-path` + `offset-distance` compose
        // into one boxed `OffsetPath` (lazily created via `offset_mut`).
        "offset-path" => {
            if let Some(v) = parse_offset_path_value(comps, u) {
                match v {
                    OffsetPathValue::None if style.offset.is_none() => {}
                    _ => offset_mut(style).path = v,
                }
            }
        }
        // E69-M3: `offset-anchor: auto | <position>`.
        "offset-anchor" => {
            let a = match comps {
                [Component::Keyword(k)] if k.eq_ignore_ascii_case("auto") => Some(OffsetAnchor::Auto),
                _ => parse_position(comps, em_basis, rem, vp)
                    .map(|(x, y)| OffsetAnchor::Position(x, y)),
            };
            if let Some(a) = a {
                offset_mut(style).anchor = a;
            }
        }
        // E69-M3: `offset` shorthand:
        // `[<offset-path>] [<offset-distance>]? [<offset-rotate>]? [/ <offset-anchor>]?`.
        // A leading `<offset-position>` is a non-goal (skipped).
        "offset" => apply_offset_shorthand(style, comps, em_basis, rem, vp),
        "offset-distance" => {
            if let [c] = comps {
                if let Some(d) = comp_length_pct(c, em_basis, rem, vp) {
                    offset_mut(style).distance = d;
                }
            }
        }
        // E69-M2: `offset-rotate: auto | reverse | <angle> | auto <angle> |
        // reverse <angle>`. `auto`/`reverse` → tangent (+0 / +π); a bare angle is
        // a Fixed angle; `auto/reverse <angle>` add to the tangent.
        "offset-rotate" => {
            use std::f32::consts::PI;
            let r = match comps {
                [Component::Keyword(k)] if k.eq_ignore_ascii_case("auto") => {
                    Some(OffsetRotate::Auto(0.0))
                }
                [Component::Keyword(k)] if k.eq_ignore_ascii_case("reverse") => {
                    Some(OffsetRotate::Auto(PI))
                }
                [c] => comp_angle_rad(c).map(OffsetRotate::Fixed),
                [Component::Keyword(k), c] if k.eq_ignore_ascii_case("auto") => {
                    comp_angle_rad(c).map(OffsetRotate::Auto)
                }
                [Component::Keyword(k), c] if k.eq_ignore_ascii_case("reverse") => {
                    comp_angle_rad(c).map(|a| OffsetRotate::Auto(PI + a))
                }
                _ => None,
            };
            if let Some(r) = r {
                offset_mut(style).rotate = r;
            }
        }
        "box-shadow" => {
            if let Some(s) = parse_box_shadow(comps, em_basis, rem, vp, style.color) {
                style.box_shadow = s;
            }
        }
        "text-shadow" => {
            // `none` → clear; parsed shadows → set. An unparseable value leaves
            // the inherited/current value (lenient).
            if let Some(s) = parse_text_shadow(comps, em_basis, rem, vp, style.color) {
                style.text_shadow = s;
            }
        }

        "outline-width" => {
            if let Some(px) =
                as_px_with(comps, em_basis, rem, vp).or_else(|| border_width_keyword(comps))
            {
                style.outline.width = px.max(0.0); // E116-M3: a math result clamps
            }
        }
        "outline-style" => {
            if let [Component::Keyword(k)] = comps {
                // `auto` (focus-ring) → Solid; otherwise reuse the border helper.
                // E116-M3: `auto` is kept; `hidden` is no outline style.
                if k.eq_ignore_ascii_case("auto") {
                    style.outline.style = BorderStyle::Solid;
                    style.outline.auto = true;
                } else if !k.eq_ignore_ascii_case("hidden") {
                    style.outline.style = style_keyword(k);
                    style.outline.auto = false;
                }
            }
        }
        "outline-color" => {
            if let Some(c) = first_color(comps) {
                style.outline.color = c;
            }
        }
        "outline-offset" => {
            if let Some(px) = as_px_with(comps, em_basis, rem, vp) {
                style.outline.offset = px;
            }
        }
        "outline" => apply_outline_shorthand(style, comps, em_basis, rem, vp),
        "opacity" => {
            if let Some(n) = single_number(comps) {
                style.opacity = n.clamp(0.0, 1.0);
            } else if let Some(p) = single_percent(comps) {
                style.opacity = (p / 100.0).clamp(0.0, 1.0);
            }
        }

        "font-size" => {
            if let Some(px) = font_size_of(comps, ctx) {
                style.font_size = px;
                style.font_size_absolute = size_is_absolute(comps).unwrap_or(style.font_size_absolute);
            }
        }
        // E85-M2
        "font" => apply_font_shorthand(style, comps, ctx),
        "font-weight" => {
            if let Some(w) = font_weight_of(comps) {
                style.font_weight = crate::computed::FontWeight(w);
            }
        }
        "font-style" => {
            if let Some(s) = font_style_of(comps) {
                style.font_style = s;
                style.set_font_extra(FONT_SLANT, comps.get(1).and_then(oblique_angle)); // E149-M2
            }
        }
        // E149-M2
        "font-stretch" => {
            let math = |c| match (c, comp_length_pct(c, em_basis, rem, vp)) {
                (Component::Function { .. }, Some(LengthPct::Percent(p))) => Some(p.max(0.0)),
                _ => None,
            };
            if let [c] = comps {
                if let Some(w) = font_stretch_of(c).or_else(|| math(c)) {
                    style.set_font_extra(FONT_STRETCH, (w != 100.0).then_some(w));
                }
            }
        }
        // shortcut: `ex-height` alone, the initial metric; read the others from the font
        // when a page asks for them.
        "font-size-adjust" => {
            match &comps[usize::from(comps.first().is_some_and(|c| is_kw(c, "ex-height")))..] {
                [c] if is_kw(c, "none") => style.set_font_extra(SIZE_ADJUST, None),
                [c] if is_kw(c, "from-font") => style.set_font_extra(SIZE_ADJUST, Some(-1.0)),
                [Component::Number(n)] if *n >= 0.0 => style.set_font_extra(SIZE_ADJUST, Some(*n)),
                _ => {}
            }
        }
        "font-synthesis-style" | "font-synthesis-weight" | "font-synthesis-small-caps"
        | "font-optical-sizing" => {
            let tag = match decl.name.as_str() {
                "font-synthesis-weight" => NO_BOLD,
                "font-synthesis-style" => NO_OBLIQUE,
                "font-synthesis-small-caps" => NO_SMALL_CAPS,
                _ => NO_OPTICAL_SIZE,
            };
            match comps {
                [c] if is_kw(c, "auto") => style.set_font_extra(tag, None),
                [c] if is_kw(c, "none") => style.set_font_extra(tag, Some(1.0)),
                _ => {}
            }
        }
        "font-synthesis" => {
            let known = ["none", "weight", "style", "small-caps", "position"];
            if !comps.is_empty() && comps.iter().all(|c| known.iter().any(|k| is_kw(c, k))) {
                let caps = (NO_SMALL_CAPS, "small-caps");
                for (tag, word) in [(NO_OBLIQUE, "style"), (NO_BOLD, "weight"), caps] {
                    let off = !comps.iter().any(|c| is_kw(c, word));
                    style.set_font_extra(tag, off.then_some(1.0));
                }
            }
        }
        "line-height" => {
            if let Some(lh) = line_height_of(comps, em_basis, rem, vp) {
                style.line_height = lh;
            }
        }
        "text-align" => {
            if let Some(a) = text_align_of(comps) {
                style.text_align = a;
            }
        }
        // E211-M2
        "text-align-last" => match text_align_of(comps) {
            Some(TextAlign::JustifyAll) => {}
            Some(a) => style.text_align_last = Some(a),
            None if comps.len() == 1 && is_kw(&comps[0], "auto") => style.text_align_last = None,
            None => {}
        },
        "text-indent" => {
            if let Some(v) = text_indent_of(comps, em_basis, rem, vp) {
                (style.text_indent, style.text_indent_on) = v;
            }
        }
        "text-justify" => {
            if let Some(j) = text_justify_of(comps) {
                style.text_justify = j;
            }
        }
        "font-family" => {
            let fam = font_family_of(comps);
            if !fam.is_empty() {
                style.font_family = fam;
            }
        }
        // E46-M1
        "font-feature-settings" => {
            if let Some(feats) = font_feature_settings_of(comps) {
                style.font_feature_settings = if feats.is_empty() {
                    None
                } else {
                    Some(Box::new(feats))
                };
            }
        }
        // E46-M1
        "font-kerning" => {
            if let Some(Component::Keyword(k)) = comps.first() {
                match k.to_ascii_lowercase().as_str() {
                    "auto" => style.font_kerning = FontKerning::Auto,
                    "normal" => style.font_kerning = FontKerning::Normal,
                    "none" => style.font_kerning = FontKerning::None,
                    _ => {}
                }
            }
        }
        // E46-M2
        "font-variant-caps" => {
            if let Some(v) = font_variant_caps_of(comps) {
                style.font_variant_caps = v;
            }
        }
        // E46-M2
        "font-variant-ligatures" => {
            if let Some(v) = font_variant_ligatures_of(comps) {
                style.font_variant_ligatures = v;
            }
        }
        // E46-M2
        "font-variant-numeric" => {
            if let Some(v) = font_variant_numeric_of(comps) {
                style.font_variant_numeric = v;
            }
        }
        "font-variant-east-asian" => {
            if let Some(v) = font_variant_east_asian_of(comps) {
                style.font_variant_east_asian = v;
            }
        }
        // E46-M2 `font-variant` shorthand (MVP: normal | small-caps | a few keywords).
        "font-variant" => {
            apply_font_variant_shorthand(style, comps);
        }
        // E46-M3
        "font-variation-settings" => {
            if let Some(vars) = font_variation_settings_of(comps) {
                style.set_font_axes(&vars);
            }
        }

        // bidi / spaced / transformed text (E6-M3)
        "direction" => {
            if let Some(d) = direction_of(comps) {
                style.direction = d;
            }
        }
        "unicode-bidi" => {
            if let Some(u) = unicode_bidi_of(comps) {
                style.unicode_bidi = u;
            }
        }
        "letter-spacing" => {
            if let Some(v) = spacing_of(comps, em_basis, rem, vp) {
                style.letter_spacing = v;
            }
        }
        "word-spacing" => {
            if let Some(v) = spacing_of(comps, em_basis, rem, vp) {
                style.word_spacing = v;
            }
        }
        // E56-M2: `initial-letter: normal | <number> [<integer>]`. Stores the
        // size (first number, lines tall); the optional sink is ignored (MVP).
        "initial-letter" => {
            style.initial_letter = initial_letter_of(comps);
        }
        "text-transform" => {
            if let Some(t) = text_transform_of(comps) {
                style.text_transform = t;
            }
        }
        "white-space" => {
            if let Some(w) = white_space_of(comps) {
                style.white_space = w;
                set_wrap(style, w == WhiteSpace::Nowrap || w == WhiteSpace::Pre);
            } else if let Some((collapse, nowrap)) = white_space_parts(comps) {
                style.white_space = collapse;
                set_wrap(style, nowrap);
            }
        }
        // E200-M2: CSS Text 4 §3.
        "white-space-collapse" => {
            if let Some((collapse, false)) = white_space_parts(comps).filter(|_| comps.len() == 1 && !is_kw(&comps[0], "wrap")) {
                let nowrap = no_wrap(style);
                style.white_space = collapse;
                set_wrap(style, nowrap);
            }
        }
        "word-break" => {
            if let Some(w) = word_break_of(comps) {
                style.word_break = w;
            }
        }
        "line-break" => {
            let v = match comps {
                [Component::Keyword(k)] => match k.to_ascii_lowercase().as_str() {
                    "auto" => Some(LineBreak::Auto),
                    "loose" => Some(LineBreak::Loose),
                    "normal" => Some(LineBreak::Normal),
                    "strict" => Some(LineBreak::Strict),
                    "anywhere" => Some(LineBreak::Anywhere),
                    _ => None,
                },
                _ => None,
            };
            if let Some(v) = v {
                style.line_break = v;
            }
        }
        "text-spacing-trim" => {
            let [Component::Keyword(k)] = comps else { return false };
            style.text_spacing_trim = match k.to_ascii_lowercase().as_str() {
                "normal" => TextSpacingTrim::Normal,
                "auto" => TextSpacingTrim::Auto,
                "space-all" => TextSpacingTrim::SpaceAll,
                "space-first" => TextSpacingTrim::SpaceFirst,
                "trim-start" => TextSpacingTrim::TrimStart,
                "trim-both" => TextSpacingTrim::TrimBoth,
                "trim-all" => TextSpacingTrim::TrimAll,
                _ => return false,
            };
        }
        "overflow-wrap" => {
            if let Some(w) = overflow_wrap_of(comps) {
                style.overflow_wrap = w;
            }
        }
        "tab-size" => {
            if let Some(t) = tab_size_of(comps, em_basis, rem, vp) {
                style.tab_size = t;
            }
        }
        "hyphenate-character" => match comps {
            [Component::Str(s)] => style.hyphenate_character = Some(s.as_str().into()),
            [c] if is_kw(c, "auto") => style.hyphenate_character = None,
            _ => {}
        },
        "hyphens" => {
            if let Some(h) = hyphens_of(comps) {
                style.hyphens = h;
            }
        }
        // E56-M3: `hanging-punctuation` — MVP stores only the `first` flag.
        "hanging-punctuation" => {
            if let Some(first) = hanging_punctuation_first_of(comps) {
                style.hanging_punctuation_first = first;
            }
        }
        // E56-M3: `text-wrap` — balance/pretty stored, behave as wrap (MVP).
        // E67-M3: `text-wrap` is the shorthand for `text-wrap-mode` + `text-wrap-style`.
        "text-wrap" => {
            if let Some(w) = text_wrap_shorthand_of(comps) {
                set_wrap(style, w == TextWrap::Nowrap);
                style.text_wrap = w;
            }
        }
        // E67-M3: `text-wrap-mode: wrap | nowrap` longhand.
        // The engine folds mode+style into the single `text_wrap` enum (MVP), so
        // `wrap` here resets to the plain wrap value; a `text-wrap-mode: wrap`
        // following a `text-wrap-style: balance` in the same block will overwrite
        // to Wrap. Real cascade independence of the two longhands is a non-goal.
        "text-wrap-mode" => {
            if let Some(w) = text_wrap_mode_of(comps) {
                set_wrap(style, w == TextWrap::Nowrap);
            }
        }
        // E67-M3: `text-wrap-style: auto | balance | stable | pretty` longhand.
        // Assumes wrapping is on; `auto`/`stable` map to plain Wrap (MVP).
        "text-wrap-style" => {
            if let Some(w) = text_wrap_style_of(comps) {
                style.text_wrap = w;
            }
        }
        // E220-M1
        "margin-trim" => {
            if let Some(v) = crate::margin_trim::MarginTrim::parse(comps) {
                style.margin_trim = v;
            }
        }
        // E219-M1
        "text-box" | "text-box-trim" | "text-box-edge" => {
            if let Some((trim, edge)) = crate::text_box::parse(&decl.name, comps) {
                if decl.name != "text-box-edge" {
                    style.text_box_trim = trim;
                }
                if decl.name != "text-box-trim" {
                    style.text_box_edge = edge;
                }
            }
        }
        "-webkit-line-clamp" | "line-clamp" | "max-lines" | "block-ellipsis" | "continue" => {
            style.line_clamp.set(&decl.name, comps);
        }
        // E125-M1: `vertical` / `block-axis` against `horizontal` / `inline-axis`.
        "-webkit-box-orient" => {
            if let [Component::Keyword(k)] = comps {
                match k.to_ascii_lowercase().as_str() {
                    "vertical" | "block-axis" => style.box_orient_vertical = true,
                    "horizontal" | "inline-axis" => style.box_orient_vertical = false,
                    _ => {}
                }
            }
        }

        // writing mode (E18-M3)
        "writing-mode" => {
            if let Some(w) = writing_mode_of(comps) {
                style.writing_mode = w;
            }
        }
        "text-orientation" => {
            if let Some(o) = text_orientation_of(comps) {
                style.text_orientation = o;
            }
        }

        // container queries (E25-M1)
        "container-type" => {
            (style.container_type, style.container_scroll) = container_type_of(comps);
        }
        "container-name" => {
            style.container_name = container_name_of(comps);
        }
        // `container: <name> [/ <type>]` shorthand.
        "container" => apply_container_shorthand(style, comps),

        // containment (E31-M1)
        "content-visibility" => {
            if let Some(Component::Keyword(k)) = comps.first() {
                style.content_visibility = match k.to_ascii_lowercase().as_str() {
                    "hidden" => ContentVisibility::Hidden,
                    "auto" => ContentVisibility::Auto,
                    _ => ContentVisibility::Visible,
                };
            }
        }
        "contain" => apply_contain(style, comps),

        // clip-path (E32-M1); optional `<geometry-box>` reference (E70-M2)
        "clip-path" => {
            if let [Component::Keyword(k)] = comps {
                if k.eq_ignore_ascii_case("none") {
                    style.clip_path = None;
                    style.clip_geometry_box = None;
                    return false;
                }
            }
            // E110-M5: an invalid value changes nothing; a lone geometry box is valid.
            if let Some((shape, gbox)) = clip_path_value(comps, u) {
                style.clip_geometry_box = gbox;
                style.clip_path = shape;
            }
        }

        // E108-M9
        "clip" => match comps {
            [Component::Keyword(k)] if k.eq_ignore_ascii_case("auto") => style.clip = None,
            [Component::Function { name, raw_args }] if name.eq_ignore_ascii_case("rect") => {
                if let Some(sides) = clip_rect(raw_args, u) {
                    style.clip = Some(Box::new(sides));
                }
            }
            _ => {}
        },

        // shape-outside (E65-M1) — reuses the basic-shape parser.
        "shape-outside" => {
            if let [Component::Keyword(k)] = comps {
                if k.eq_ignore_ascii_case("none") {
                    style.shape_outside = None;
                    return false;
                }
            }
            // E212-M2: `<image> | <basic-shape> || <shape-box>`
            let area = |c: &Component| match c {
                Component::Keyword(k) => clip_geometry_box(k).filter(|b| b.of_box() == *b),
                _ => None,
            };
            let shape = |c: &Component| parse_clip_path(std::slice::from_ref(c), u);
            let value = match comps {
                [one] => (area(one).map(ShapeOutside::Area))
                    .or_else(|| shape(one).map(|s| ShapeOutside::Shape(s, ClipGeometryBox::MarginBox)))
                    .or_else(|| parse_one_mask_image(comps, u).map(ShapeOutside::Image)),
                [a, b] => (shape(a).zip(area(b)).or_else(|| shape(b).zip(area(a)))).map(|(s, a)| ShapeOutside::Shape(s, a)),
                _ => None,
            };
            if value.is_some() {
                style.shape_outside = value.map(Box::new);
            }
        }

        "shape-margin" => {
            if let [one] = comps {
                if let Some(l) = comp_length_pct(one, em_basis, rem, vp) {
                    style.shape_margin = l;
                }
            }
        }

        "shape-image-threshold" => {
            if let Some(v) = single_number(comps).or_else(|| single_percent(comps).map(|p| p / 100.0)) {
                style.shape_image_threshold = v.clamp(0.0, 1.0);
            }
        }

        // E25-M2: logical (flow-relative) box properties → physical sides via
        // writing-mode + direction.
        "margin-inline-start" => {
            set_logical(style, comps, em_basis, rem, vp, Fam::Margin, true, true)
        }
        "margin-inline-end" => {
            set_logical(style, comps, em_basis, rem, vp, Fam::Margin, true, false)
        }
        "margin-block-start" => {
            set_logical(style, comps, em_basis, rem, vp, Fam::Margin, false, true)
        }
        "margin-block-end" => {
            set_logical(style, comps, em_basis, rem, vp, Fam::Margin, false, false)
        }
        "margin-inline" => set_logical_pair(style, comps, em_basis, rem, vp, Fam::Margin, true),
        "margin-block" => set_logical_pair(style, comps, em_basis, rem, vp, Fam::Margin, false),
        "padding-inline-start" => {
            set_logical(style, comps, em_basis, rem, vp, Fam::Padding, true, true)
        }
        "padding-inline-end" => {
            set_logical(style, comps, em_basis, rem, vp, Fam::Padding, true, false)
        }
        "padding-block-start" => {
            set_logical(style, comps, em_basis, rem, vp, Fam::Padding, false, true)
        }
        "padding-block-end" => {
            set_logical(style, comps, em_basis, rem, vp, Fam::Padding, false, false)
        }
        "padding-inline" => set_logical_pair(style, comps, em_basis, rem, vp, Fam::Padding, true),
        "padding-block" => set_logical_pair(style, comps, em_basis, rem, vp, Fam::Padding, false),
        "inset-inline-start" => {
            set_logical(style, comps, em_basis, rem, vp, Fam::Inset, true, true)
        }
        "inset-inline-end" => set_logical(style, comps, em_basis, rem, vp, Fam::Inset, true, false),
        "inset-block-start" => {
            set_logical(style, comps, em_basis, rem, vp, Fam::Inset, false, true)
        }
        "inset-block-end" => set_logical(style, comps, em_basis, rem, vp, Fam::Inset, false, false),
        "inset-inline" => set_logical_pair(style, comps, em_basis, rem, vp, Fam::Inset, true),
        "inset-block" => set_logical_pair(style, comps, em_basis, rem, vp, Fam::Inset, false),
        "inline-size" => set_logical_size(style, comps, em_basis, rem, vp, SizeKind::Main, true),
        "block-size" => set_logical_size(style, comps, em_basis, rem, vp, SizeKind::Main, false),
        "min-inline-size" => set_logical_size(style, comps, em_basis, rem, vp, SizeKind::Min, true),
        "min-block-size" => set_logical_size(style, comps, em_basis, rem, vp, SizeKind::Min, false),
        "max-inline-size" => set_logical_size(style, comps, em_basis, rem, vp, SizeKind::Max, true),
        "max-block-size" => set_logical_size(style, comps, em_basis, rem, vp, SizeKind::Max, false),
        // E107-M5: `inset` = top / right / bottom / left (1–4 values).
        "inset" => {
            if let Some(sides) = shorthand_lengths(comps, em_basis, rem, vp, false) {
                [style.top, style.right, style.bottom, style.left] = sides;
                if let Some(a) = style.anchor.as_mut() {
                    a.sides = Default::default();
                }
            }
        }
        // E107-M5: per-corner radii, physical and flow-relative.
        "border-top-left-radius" => set_corner_radius(style, 0, comps, em_basis, rem, vp),
        "border-top-right-radius" => set_corner_radius(style, 1, comps, em_basis, rem, vp),
        "border-bottom-right-radius" => set_corner_radius(style, 2, comps, em_basis, rem, vp),
        "border-bottom-left-radius" => set_corner_radius(style, 3, comps, em_basis, rem, vp),
        "border-start-start-radius" => {
            let i = logical_corner(style, true, true);
            set_corner_radius(style, i, comps, em_basis, rem, vp)
        }
        "border-start-end-radius" => {
            let i = logical_corner(style, true, false);
            set_corner_radius(style, i, comps, em_basis, rem, vp)
        }
        "border-end-start-radius" => {
            let i = logical_corner(style, false, true);
            set_corner_radius(style, i, comps, em_basis, rem, vp)
        }
        "border-end-end-radius" => {
            let i = logical_corner(style, false, false);
            set_corner_radius(style, i, comps, em_basis, rem, vp)
        }
        // E107-M5: parse-and-store only.
        "cursor" => {
            // `[<url> [<x> <y>]?,]* <keyword>`: only the fallback keyword is kept.
            if let Some(Component::Keyword(k)) = comps.last() {
                if let Some(i) = CURSOR_KEYWORDS
                    .iter()
                    .position(|c| k.eq_ignore_ascii_case(c))
                {
                    style.cursor = i as u8;
                }
            }
        }
        "user-select" => {
            if let [Component::Keyword(k)] = comps {
                if let Some(i) = USER_SELECT_KEYWORDS
                    .iter()
                    .position(|c| k.eq_ignore_ascii_case(c))
                {
                    style.user_select = i as u8;
                }
            }
        }

        "text-decoration-line" => {
            if let Some(line) = text_decoration_of(comps) {
                style.text_decoration_line = line;
            }
        }
        // E41-M1: the shorthand parses its parts in any order; those left out are
        // initial (E108-M9).
        "text-decoration" => {
            let line = text_decoration_of(comps);
            let color = first_color(comps).filter(|_| !own_color);
            let kind = text_decoration_style_of(comps);
            let thickness = comps
                .iter()
                .find_map(|c| text_decoration_thickness_of(std::slice::from_ref(c), em_basis, rem, vp));
            if line.is_some() || color.is_some() || kind.is_some() || thickness.is_some() {
                style.text_decoration_line = line.unwrap_or(TextDecorationLine::NONE);
                style.text_decoration_color = color;
                style.text_decoration_style = kind.unwrap_or(TextDecorationStyle::Solid);
                style.text_decoration_thickness = thickness.flatten();
            }
        }
        "text-decoration-color" => {
            if let Some(c) = first_color(comps) {
                style.text_decoration_color = Some(c).filter(|_| !own_color);
            }
        }
        "text-decoration-style" => {
            if let Some(s) = text_decoration_style_of(comps) {
                style.text_decoration_style = s;
            }
        }
        // E41-M2: explicit line thickness; `auto` → None (derived default).
        "text-decoration-thickness" => {
            if let Some(t) = text_decoration_thickness_of(comps, em_basis, rem, vp) {
                style.text_decoration_thickness = t;
            }
        }
        // E108-M9
        "text-decoration-skip-ink" => match comps {
            [Component::Keyword(k)] if k.eq_ignore_ascii_case("none") => style.text_decoration_skip_ink = false,
            [Component::Keyword(k)] if k.eq_ignore_ascii_case("auto") || k.eq_ignore_ascii_case("all") => {
                style.text_decoration_skip_ink = true
            }
            _ => {}
        },
        "text-underline-position" => {
            let has = |w: &str| comps.iter().any(|c| matches!(c, Component::Keyword(k) if k.eq_ignore_ascii_case(w)));
            let of = [
                ("left", UnderlinePosition::Left),
                ("right", UnderlinePosition::Right),
                ("under", UnderlinePosition::Under),
                ("auto", UnderlinePosition::Auto),
                ("from-font", UnderlinePosition::Auto),
            ];
            if let Some((_, p)) = of.into_iter().find(|(w, _)| has(w)) {
                style.text_underline_position = p;
            }
        }
        // E41-M2: vertical underline offset.
        "text-underline-offset" => {
            if let Some(o) = text_underline_offset_of(comps, em_basis, rem, vp) {
                style.text_underline_offset = o;
            }
        }
        // E41-M3: text-emphasis longhands + shorthand.
        "text-emphasis-style" => {
            style.text_emphasis = text_emphasis_style_of(comps).map(Box::new);
        }
        "text-emphasis-color" => {
            if let Some(c) = first_color(comps) {
                style.text_emphasis_color = Some(c).filter(|_| !own_color);
            }
        }
        "text-emphasis-position" => {
            if let Some(over) = text_emphasis_position_of(comps) {
                style.text_emphasis_over = over;
                style.text_emphasis_right = !comps.iter().any(|c| matches!(c, Component::Keyword(k) if k.eq_ignore_ascii_case("left")));
            }
        }
        // The `text-emphasis` shorthand sets style + color (not position).
        "text-emphasis" => {
            style.text_emphasis = text_emphasis_style_of(comps).map(Box::new);
            if let Some(c) = first_color(comps) {
                style.text_emphasis_color = Some(c).filter(|_| !own_color);
            }
        }
        // E51-M1: accent-color — `auto` = UA default (None), else a color.
        "accent-color" => {
            if comps
                .iter()
                .any(|c| matches!(c, Component::Keyword(k) if k.eq_ignore_ascii_case("auto")))
            {
                style.accent_color = None;
            } else if let Some(c) = first_color(comps) {
                style.accent_color = Some(c);
            }
        }
        // E51-M2: appearance / -webkit-appearance — `none` strips UA chrome,
        // `auto` (and any other value) keeps it.
        "appearance" => {
            style.appearance_none = comps
                .iter()
                .any(|c| matches!(c, Component::Keyword(k) if k.eq_ignore_ascii_case("none")));
            style.appearance_textfield = comps
                .iter()
                .any(|c| matches!(c, Component::Keyword(k) if k.eq_ignore_ascii_case("textfield")));
        }
        // E51-M3: caret-color — `auto` = UA default (None), else a color.
        "caret-color" => {
            if comps
                .iter()
                .any(|c| matches!(c, Component::Keyword(k) if k.eq_ignore_ascii_case("auto")))
            {
                style.caret_color = None;
            } else if let Some(c) = first_color(comps) {
                style.caret_color = Some(c);
            }
        }
        "touch-action" => {
            // E177-M2
            let words: Option<Vec<&str>> = comps
                .iter()
                .map(|c| match c {
                    Component::Keyword(k) => Some(k.as_str()),
                    _ => None,
                })
                .collect();
            if let Some(action) = words.and_then(|w| crate::TouchAction::parse(&w.join(" "))) {
                style.touch_action = action;
            }
        }
        "pointer-events" => {
            if let [Component::Keyword(k)] = comps {
                style.pointer_events = match k.to_ascii_lowercase().as_str() {
                    "auto" => PointerEvents::Auto,
                    "none" => PointerEvents::None,
                    "bounding-box" => PointerEvents::BoundingBox,
                    "visiblepainted" => PointerEvents::Visiblepainted,
                    "visiblefill" => PointerEvents::Visiblefill,
                    "visiblestroke" => PointerEvents::Visiblestroke,
                    "visible" => PointerEvents::Visible,
                    "painted" => PointerEvents::Painted,
                    "fill" => PointerEvents::Fill,
                    "stroke" => PointerEvents::Stroke,
                    "all" => PointerEvents::All,
                    _ => return false,
                };
            }
        }
        // E83-M3: visibility. An invalid value is ignored.
        "visibility" => {
            if let [Component::Keyword(k)] = comps {
                match k.to_ascii_lowercase().as_str() {
                    "visible" => style.visibility = Visibility::Visible,
                    "hidden" => style.visibility = Visibility::Hidden,
                    "collapse" => style.visibility = Visibility::Collapse,
                    _ => {}
                }
            }
        }
        // E51-M3: `all` only takes CSS-wide keywords → `copy_property` (E84-M3).
        "list-style-type" => {
            if let Some(t) = list_style_type_of(comps) {
                style.list_style_type = t;
                style.list_style_custom = None; // E42-M3: built-in wins.
            } else if let Some(data) = resolve_custom_counter_style(comps, ctx.counter_styles) {
                // E42-M3: an unknown ident naming a registered `@counter-style`.
                style.list_style_custom = Some(Box::new(data));
            }
        }
        // E53-M1: `list-style-image: url(...)` → the marker image; `none` → None.
        "list-style-image" => {
            if let Some(img) = list_style_image_of(comps) {
                style.list_style_image = img;
            }
        }
        "list-style-position" => {
            if let [Component::Keyword(k)] = comps {
                style.list_style_position = list_style_position_of(k).unwrap_or(style.list_style_position);
            }
        }
        "list-style" => apply_list_style_shorthand(style, comps),

        "position" => {
            if let Some(p) = position_of(comps) {
                style.position = p;
            }
        }
        "float" => {
            if let Some(f) = float_of(comps) {
                style.float = f;
            }
        }
        "clear" => {
            if let Some(c) = clear_of(comps) {
                style.clear = c;
            }
        }
        // E108-M8
        "overflow" | "overflow-x" | "overflow-y" | "overflow-block" | "overflow-inline" => {
            let Some((first, second)) = overflow_of(comps) else { return false };
            let across = style.writing_mode.is_vertical();
            let o = &mut style.overflow;
            match decl.name.as_str() {
                "overflow" => (o.x, o.y) = (first, second.unwrap_or(first)),
                _ if second.is_some() => return false,
                "overflow-x" => o.x = first,
                "overflow-y" => o.y = first,
                "overflow-inline" if !across => o.x = first,
                "overflow-block" if across => o.x = first,
                _ => o.y = first,
            }
        }
        // E142-M1: `<visual-box> || <length>`
        "overflow-clip-margin" => {
            let (mut edge, mut by) = (None, None);
            for c in comps {
                let named = match c {
                    Component::Keyword(k) => match k.to_ascii_lowercase().as_str() {
                        "border-box" => Some(BgGeometryBox::BorderBox),
                        "padding-box" => Some(BgGeometryBox::PaddingBox),
                        "content-box" => Some(BgGeometryBox::ContentBox),
                        _ => None,
                    },
                    _ => None,
                };
                if named.is_some() && edge.is_none() {
                    edge = named;
                    continue;
                }
                let px = as_px_with(std::slice::from_ref(c), em_basis, rem, vp);
                if px.is_none() || by.is_some() {
                    return false;
                }
                by = px;
            }
            if edge.is_some() || by.is_some() {
                let edge = edge.unwrap_or(BgGeometryBox::PaddingBox);
                style.overflow_clip_margin = (edge, by.unwrap_or(0.0));
            }
        }
        "text-overflow" => {
            if let Some(t) = text_overflow_of(comps) {
                style.text_overflow = t;
            }
        }
        // E37-M3
        "scrollbar-width" => {
            if let Some(w) = scrollbar_width_of(comps) {
                style.scrollbar_width = w;
            }
        }
        // E60-M1
        "scrollbar-gutter" => {
            if let Some(g) = scrollbar_gutter_of(comps) {
                style.scrollbar_gutter = g;
            }
        }
        // E37-M3
        "scrollbar-color" => {
            if let Some(pair) = scrollbar_color_of(comps) {
                style.scrollbar_color = Some(pair);
            }
        }
        // E37-M3: parse-and-store only (snap geometry / smooth-scroll deferred).
        // E51-M3: the three values are folded into one boxed `ScrollSnap`.
        "scroll-snap-type" => {
            if let Some(s) = keywords_string(comps) {
                style.scroll_snap.get_or_insert_with(Default::default).snap_type = Some(s.into());
            }
        }
        // E37-M3
        "scroll-snap-align" => {
            if let Some(s) = keywords_string(comps) {
                style.scroll_snap.get_or_insert_with(Default::default).snap_align = Some(s.into());
            }
        }
        // E37-M3
        "scroll-behavior" => {
            if let Some(s) = keywords_string(comps) {
                style.scroll_snap.get_or_insert_with(Default::default).behavior = Some(s.into());
            }
        }
        // E60-M2: scroll-padding (LengthPct, `auto`/0 default) + scroll-margin
        // (px). Parse-and-store only; M3 snap geometry consumes them. NOT
        // inherited. Each writes into the boxed `scroll_inset`.
        // E226-M1
        "scroll-snap-stop" => {
            style.scroll_snap.get_or_insert_with(Default::default).always = matches!(comps, [c] if is_kw(c, "always"));
        }
        name if scroll_side(name).is_some() => {
            let (margin, inline, ends) = scroll_side(name).expect("asked above");
            for (i, &start) in ends.iter().enumerate() {
                let side = map_side(style.writing_mode, style.direction, inline, start) as usize;
                // (The end of a pair of one value is that one.)
                let Some(c) = comps.get(i).or(comps.first()) else { break };
                match margin {
                    true => set_scroll_margin(std::slice::from_ref(c), em_basis, rem, vp, style, side),
                    false => set_scroll_pad(std::slice::from_ref(c), em_basis, rem, vp, style, side),
                }
            }
        }
        "scroll-padding-top" => set_scroll_pad(comps, em_basis, rem, vp, style, 0),
        "scroll-padding-right" => set_scroll_pad(comps, em_basis, rem, vp, style, 1),
        "scroll-padding-bottom" => set_scroll_pad(comps, em_basis, rem, vp, style, 2),
        "scroll-padding-left" => set_scroll_pad(comps, em_basis, rem, vp, style, 3),
        "scroll-padding" => {
            if let Some(sides) = scroll_pad_shorthand(comps, em_basis, rem, vp) {
                style.scroll_inset.get_or_insert_with(Default::default).padding = sides;
            }
        }
        "scroll-margin-top" => set_scroll_margin(comps, em_basis, rem, vp, style, 0),
        "scroll-margin-right" => set_scroll_margin(comps, em_basis, rem, vp, style, 1),
        "scroll-margin-bottom" => set_scroll_margin(comps, em_basis, rem, vp, style, 2),
        "scroll-margin-left" => set_scroll_margin(comps, em_basis, rem, vp, style, 3),
        "scroll-margin" => {
            if let Some(sides) = shorthand_px(comps, em_basis, rem, vp) {
                style.scroll_inset.get_or_insert_with(Default::default).margin = sides;
            }
        }
        "top" => set_inset(comps, em_basis, rem, vp, style, 0),
        "right" => set_inset(comps, em_basis, rem, vp, style, 1),
        "bottom" => set_inset(comps, em_basis, rem, vp, style, 2),
        "left" => set_inset(comps, em_basis, rem, vp, style, 3),

        // CSS Anchor Positioning (E71-M1).
        "anchor-name" => {
            if let Some(name) = parse_dashed_ident(comps) {
                anchor_mut(style).name = Some(name);
            } else if matches!(comps, [Component::Keyword(k)] if k.eq_ignore_ascii_case("none")) {
                if let Some(a) = style.anchor.as_mut() {
                    a.name = None;
                }
            }
        }
        "position-anchor" => {
            if let Some(name) = parse_dashed_ident(comps) {
                anchor_mut(style).default_anchor = Some(name);
            }
        }
        // `inset-area` is the legacy name for `position-area` (E71-M3).
        "position-area" | "inset-area" => {
            if matches!(comps, [Component::Keyword(k)] if k.eq_ignore_ascii_case("none")) {
                if let Some(a) = style.anchor.as_mut() {
                    a.position_area = None;
                }
            } else if let Some(pa) = parse_position_area(comps) {
                anchor_mut(style).position_area = Some(pa);
            }
        }
        // `position-try` / `position-try-fallbacks` (E71-M3, MVP): recognise the
        // `flip-block`/`flip-inline` keywords → enable flip-on-overflow. `none`
        // disables. Any other fallback list value is ignored.
        "position-try" | "position-try-fallbacks" => {
            let mut block = false;
            let mut inline = false;
            let mut none = false;
            for c in comps {
                if let Component::Keyword(k) = c {
                    match k.to_ascii_lowercase().as_str() {
                        "flip-block" => block = true,
                        "flip-inline" => inline = true,
                        "none" => none = true,
                        _ => {}
                    }
                }
            }
            if none {
                if let Some(a) = style.anchor.as_mut() {
                    a.try_flip_block = false;
                    a.try_flip_inline = false;
                }
            } else if block || inline {
                let a = anchor_mut(style);
                a.try_flip_block = block;
                a.try_flip_inline = inline;
            }
        }

        "flex-direction" => {
            if let Some(d) = flex_direction_of(comps) {
                style.flex_direction = d;
            }
        }
        "flex-wrap" => {
            if let Some(w) = flex_wrap_of(comps) {
                style.flex_wrap = w;
            }
        }
        // E107-M5: `flex-flow: <direction> || <wrap>`, an omitted part reset.
        "flex-flow" => {
            if let Some((d, w)) = flex_flow_of(comps) {
                style.flex_direction = d;
                style.flex_wrap = w;
            }
        }
        // E107-M5: `order: <integer>` (flex / grid item order).
        "order" => {
            if let [Component::Number(n)] = comps {
                if n.fract() == 0.0 {
                    style.order = *n as i32;
                }
            }
        }
        "justify-content" => {
            if let Some(j) = justify_content_of(comps, true) {
                style.justify_content = j;
                style.justify_content_safe = overflow_word(comps);
            }
        }
        "align-items" => {
            if let Some(a) = align_items_of(comps, false) {
                style.align_items = a;
            }
        }
        "align-self" => {
            if let Some(a) = align_self_of(comps, false) {
                style.align_self = a;
                style.align_self_safe = overflow_word(comps);
            }
        }
        "flex-grow" => {
            if let Some(g) = single_number(comps).filter(|g| *g >= 0.0) {
                style.flex_grow = g;
            }
        }
        "flex-shrink" => {
            if let Some(s) = single_number(comps).filter(|s| *s >= 0.0) {
                style.flex_shrink = s;
            }
        }
        "flex-basis" => {
            if let Some(l) = as_basis(comps, em_basis, rem, vp) {
                style.flex_basis = l;
            }
        }
        "flex" => apply_flex_shorthand(style, comps, em_basis, rem, vp),

        "row-gap" => {
            if let Some(gap) = gap_of(comps, em_basis, rem, vp) {
                style.row_gap = gap;
            }
        }
        "column-gap" => {
            if let Some(gap) = gap_of(comps, em_basis, rem, vp) {
                style.column_gap = gap;
            }
        }
        "gap" => apply_gap_shorthand(style, comps, em_basis, rem, vp),

        // multi-column (E18-M2)
        "column-count" => {
            if let [Component::Keyword(k)] = comps {
                if k.eq_ignore_ascii_case("auto") {
                    style.column_count = None;
                }
            } else if let Some(n) = single_number(comps) {
                if n >= 1.0 && !decl.value.raw.contains('.') {
                    style.column_count = Some(n as u32);
                }
            }
        }
        "column-width" => {
            if let [Component::Keyword(k)] = comps {
                if k.eq_ignore_ascii_case("auto") {
                    style.column_width = None;
                }
            } else if let Some(Length::Px(px)) = column_size(comps, em_basis, rem, vp) {
                style.column_width = Some(Length::Px(px));
            }
        }
        // E66-M2: column-span: none | all
        "column-span" => {
            if let [Component::Keyword(k)] = comps {
                if k.eq_ignore_ascii_case("all") {
                    style.column_span = crate::computed::ColumnSpan::All;
                } else if k.eq_ignore_ascii_case("none") {
                    style.column_span = crate::computed::ColumnSpan::None;
                }
            }
        }
        // E66-M3: column-fill: balance | auto
        "column-fill" => {
            if let [Component::Keyword(k)] = comps {
                if k.eq_ignore_ascii_case("auto") {
                    style.column_fill = crate::computed::ColumnFill::Auto;
                } else if k.eq_ignore_ascii_case("balance") {
                    style.column_fill = crate::computed::ColumnFill::Balance;
                }
            }
        }
        // E214-M4
        "column-height" => match comps {
            [Component::Keyword(k)] if k.eq_ignore_ascii_case("auto") => style.column_height = None,
            _ => {
                if let Some(Length::Px(px)) = column_size(comps, em_basis, rem, vp) {
                    style.column_height = Some(Length::Px(px));
                }
            }
        },
        "column-wrap" => {
            if let [Component::Keyword(k)] = comps {
                style.column_wrap = match k.to_ascii_lowercase().as_str() {
                    "auto" => crate::ColumnWrap::Auto,
                    "nowrap" => crate::ColumnWrap::Nowrap,
                    "wrap" => crate::ColumnWrap::Wrap,
                    _ => style.column_wrap,
                };
            }
        }
        "columns" => {
            for (name, value) in crate::shorthands::expand("columns", &crate::serialize::components(comps)).unwrap_or_default() {
                let value = starfish_css::Value { components: starfish_css::parse_component_values(&value), raw: value };
                let longhand = Declaration { name: name.into(), value, important: decl.important };
                apply_declaration(style, &longhand, ctx, custom);
            }
        }
        // E142-M3 (the old names: CSS Break 3 §3.4, Compatibility)
        "break-before" | "page-break-before" | "-webkit-column-break-before" => {
            let Some(b) = break_of(comps, &decl.name) else { return false };
            style.breaks.0 = b;
        }
        "break-after" | "page-break-after" | "-webkit-column-break-after" => {
            let Some(b) = break_of(comps, &decl.name) else { return false };
            style.breaks.1 = b;
        }
        "break-inside" | "page-break-inside" | "-webkit-column-break-inside" => {
            let Some(b) = break_of(comps, &decl.name) else { return false };
            style.breaks.2 = b;
        }
        "orphans" | "widows" => {
            let Some(n) = single_number(comps).filter(|n| *n >= 1.0 && n.fract() == 0.0) else {
                return false;
            };
            match decl.name.as_str() {
                "orphans" => style.orphans = n as u32,
                _ => style.widows = n as u32,
            }
        }

        "border-spacing" => apply_border_spacing(style, comps, em_basis, rem, vp),
        "border-collapse" => {
            if let Some(bc) = border_collapse_of(comps) {
                style.border_collapse = bc;
            }
        }
        // E40-M2: `table-layout: auto | fixed`.
        "table-layout" => {
            if let [Component::Keyword(k)] = comps {
                match k.to_ascii_lowercase().as_str() {
                    "auto" => style.table_layout = TableLayout::Auto,
                    "fixed" => style.table_layout = TableLayout::Fixed,
                    _ => {}
                }
            }
        }
        // E40-M3: `caption-side: top | bottom`.
        "caption-side" => {
            if let [Component::Keyword(k)] = comps {
                match k.to_ascii_lowercase().as_str() {
                    "top" => style.caption_side = CaptionSide::Top,
                    "bottom" => style.caption_side = CaptionSide::Bottom,
                    _ => {}
                }
            }
        }

        // E108-M7
        "empty-cells" => match comps {
            [Component::Keyword(k)] if k.eq_ignore_ascii_case("show") => style.hide_empty_cells = false,
            [Component::Keyword(k)] if k.eq_ignore_ascii_case("hide") => style.hide_empty_cells = true,
            _ => {}
        },

        "grid-template-columns" => {
            if let Some(list) = grid::track_list(comps, u) {
                grid::set_columns(style, list);
            }
        }
        "grid-template-rows" => {
            if let Some(list) = grid::track_list(comps, u) {
                grid::set_rows(style, list);
            }
        }
        "grid-column" => {
            if let Some(g) = grid::lines(comps) {
                style.grid_column = g;
            }
        }
        "grid-row" => {
            if let Some(g) = grid::lines(comps) {
                style.grid_row = g;
            }
        }
        "grid-column-start" => {
            if let Some(line) = grid::placement(comps) {
                style.grid_column.start = line;
            }
        }
        "grid-column-end" => {
            if let Some(line) = grid::placement(comps) {
                style.grid_column.end = line;
            }
        }
        "grid-row-start" => {
            if let Some(line) = grid::placement(comps) {
                style.grid_row.start = line;
            }
        }
        "grid-row-end" => {
            if let Some(line) = grid::placement(comps) {
                style.grid_row.end = line;
            }
        }

        // grid alignment + areas (E5-M2)
        "justify-items" => {
            if let Some(a) = align_items_of(comps, true) {
                style.justify_items = a;
            }
        }
        "justify-self" => {
            if let Some(a) = align_self_of(comps, true) {
                style.justify_self = a;
                style.justify_self_safe = overflow_word(comps);
            }
        }
        "align-content" => {
            if let Some(j) = justify_content_of(comps, false) {
                style.align_content = j;
                style.align_content_safe = overflow_word(comps);
            }
        }
        // E25-M3: place-* shorthands → the align/justify longhand pair.
        "place-content" => apply_place_content(style, comps),
        "place-items" => apply_place_items(style, comps),
        "place-self" => apply_place_self(style, comps),
        "grid-template-areas" => {
            if let Some(a) = grid::template_areas(comps) {
                style.grid_template_areas = a;
            }
        }
        // An invalid value changes nothing.
        "grid-area" => drop(grid::apply_area(style, comps)),
        "grid-template" => drop(grid::apply_template(style, comps, u)), // E107-M5
        "grid" => drop(grid::apply_grid(style, comps, u)),
        // `[ row | column ] || dense` (E50-M3, E108-M4).
        "grid-auto-flow" => {
            let has = |kw: &str| {
                comps.iter().any(|c| matches!(c, Component::Keyword(k) if k.eq_ignore_ascii_case(kw)))
            };
            let (row, column, dense) = (has("row"), has("column"), has("dense"));
            if !comps.is_empty() && comps.len() == [row, column, dense].iter().filter(|b| **b).count()
                && !(row && column)
            {
                style.grid_auto_flow_dense = dense;
                style.grid_auto_flow_column = column;
            }
        }
        // E213-M1: (`flow-tolerance` is the former name.)
        "fit-tolerance" | "flow-tolerance" => {
            let value = match comps {
                [Component::Keyword(k)] if k.eq_ignore_ascii_case("normal") => Some(FitTolerance::Normal),
                [Component::Keyword(k)] if k.eq_ignore_ascii_case("infinite") => Some(FitTolerance::Infinite),
                [one] => comp_length_pct(one, em_basis, rem, vp).map(FitTolerance::Within),
                _ => None,
            };
            let negative = |v: &FitTolerance| matches!(v, FitTolerance::Within(LengthPct::Px(v) | LengthPct::Percent(v)) if *v < 0.0);
            match value {
                // Only a math function may come out below zero.
                Some(v) if negative(&v) && matches!(comps, [Component::Function { .. }]) => {
                    style.fit_tolerance = FitTolerance::Within(LengthPct::Px(0.0));
                }
                Some(v) if !negative(&v) => style.fit_tolerance = v,
                _ => {}
            }
        }
        "grid-lanes-direction" => {
            let words: Vec<String> = comps.iter().filter_map(|c| match c {
                Component::Keyword(k) => Some(k.to_ascii_lowercase()),
                _ => None,
            }).collect();
            let words: Vec<&str> = if words.len() == comps.len() { words.iter().map(String::as_str).collect() } else { Vec::new() };
            let of = |rows: &str, rest: &[&str]| {
                let has = |w| rest.contains(&w);
                let (fill_reverse, track_reverse) = (has("fill-reverse"), has("track-reverse"));
                let known = rest.len() == usize::from(fill_reverse) + usize::from(track_reverse);
                (known && matches!(rows, "row" | "column")).then_some(LanesDirection { rows: Some(rows == "row"), fill_reverse, track_reverse })
            };
            let value = match words[..] {
                ["normal"] => Some(LanesDirection::default()),
                [rows, ref rest @ ..] => of(rows, rest),
                [] => None,
            };
            if let Some(v) = value {
                style.grid_lanes_direction = v;
            }
        }
        "grid-lanes-pack" => match comps {
            [Component::Keyword(k)] if k.eq_ignore_ascii_case("normal") => style.grid_lanes_dense = false,
            [Component::Keyword(k)] if k.eq_ignore_ascii_case("dense") => style.grid_lanes_dense = true,
            _ => {}
        },
        // E108-M4
        "grid-auto-columns" | "grid-auto-rows" => {
            let sizes = grid::auto_tracks(comps, u);
            if let Some(t) = sizes.filter(|t| !t.is_empty()) {
                match decl.name.as_str() {
                    "grid-auto-rows" => style.grid_auto_rows = t,
                    _ => style.grid_auto_columns = t,
                }
            }
        }

        // transforms (E5-M3)
        "transform" => {
            if let Some(t) = parse_transform(comps, em_basis, rem, vp) {
                style.transform = t;
                style.transform_declared = true; // E148-M4
            }
        }
        "transform-origin" => {
            if let Some((x, y, z)) = parse_transform_origin(comps, em_basis, rem, vp) {
                style.transform_origin = (x, y);
                style.transform_origin_declared = true; // E148-M4
                if z != 0.0 || style.space.is_some() {
                    style.space.get_or_insert_with(Box::default).origin_z = z;
                }
            }
        }
        // individual transform properties (E45-M1)
        "translate" => {
            if is_none_kw(comps) {
                individual_transform_mut(style).translate = None;
            } else if let Some((x, y, z)) = parse_translate(comps, em_basis, rem, vp) {
                let own = individual_transform_mut(style);
                (own.translate, own.translate_z) = (Some((x, y)), z);
            }
        }
        "rotate" => {
            if is_none_kw(comps) {
                individual_transform_mut(style).rotate = None;
            } else if let Some((angle, axis)) = parse_rotate(comps) {
                let own = individual_transform_mut(style);
                (own.rotate, own.rotate_axis) = (Some(angle), axis);
            }
        }
        "scale" => {
            if is_none_kw(comps) {
                individual_transform_mut(style).scale = None;
            } else if let Some((x, y, z)) = parse_scale(comps) {
                let own = individual_transform_mut(style);
                (own.scale, own.scale_z) = (Some((x, y)), z);
            }
        }
        // E148-M1
        "perspective" => {
            let distance = match comps {
                _ if is_none_kw(comps) => Some(None),
                [c] => match comp_length_pct(c, em_basis, rem, vp) {
                    Some(LengthPct::Px(v)) if v >= 0.0 => Some(Some(v)),
                    _ => None,
                },
                _ => None,
            };
            if let Some(d) = distance {
                style.space.get_or_insert_with(Box::default).perspective = d;
            }
        }
        "perspective-origin" => {
            if let Some(o) = parse_position(comps, em_basis, rem, vp) {
                style.space.get_or_insert_with(Box::default).perspective_origin = o;
            }
        }
        "transform-box" => {
            let of = |k: &str| {
                Some(match k.to_ascii_lowercase().as_str() {
                    "content-box" => TransformBox::ContentBox,
                    "border-box" => TransformBox::BorderBox,
                    "fill-box" => TransformBox::FillBox,
                    "stroke-box" => TransformBox::StrokeBox,
                    "view-box" => TransformBox::ViewBox,
                    _ => return None,
                })
            };
            if let [Component::Keyword(k)] = comps {
                if let Some(b) = of(k) {
                    style.space.get_or_insert_with(Box::default).transform_box = b;
                }
            }
        }
        "transform-style" => {
            if let [Component::Keyword(k)] = comps {
                if k.eq_ignore_ascii_case("preserve-3d") {
                    style.transform_style_preserve3d = true;
                } else if k.eq_ignore_ascii_case("flat") {
                    style.transform_style_preserve3d = false;
                }
            }
        }
        "backface-visibility" => {
            if let [Component::Keyword(k)] = comps {
                if k.eq_ignore_ascii_case("hidden") {
                    style.backface_visibility_hidden = true;
                } else if k.eq_ignore_ascii_case("visible") {
                    style.backface_visibility_hidden = false;
                }
            }
        }
        // filter (E21-M1)
        "filter" => {
            if let Some(f) = parse_filter(comps, style.color) {
                style.filter = f;
            }
        }
        // blend modes (E21-M2)
        "mix-blend-mode" => {
            if let [Component::Keyword(k)] = comps {
                let add = k.eq_ignore_ascii_case("plus-lighter").then_some(BlendMode::PlusLighter); // E215-M5
                if let Some(m) = blend_mode_kw(k).or(add) {
                    style.mix_blend_mode = m;
                }
            }
        }
        "background-blend-mode" => {
            // One mode per comma group; each group is a single keyword.
            let modes: Vec<BlendMode> = comps
                .split(|c| matches!(c, Component::Comma))
                .filter_map(|seg| match seg {
                    [Component::Keyword(k)] => blend_mode_kw(k),
                    _ => None,
                })
                .collect();
            if !modes.is_empty() {
                style.background_blend_mode = modes;
            }
        }
        "isolation" => {
            if let [Component::Keyword(k)] = comps {
                style.isolation = if k.eq_ignore_ascii_case("isolate") {
                    Isolation::Isolate
                } else {
                    Isolation::Auto
                };
            }
        }
        // E54-M1: `z-index: auto | <integer>` (negative allowed). NOT inherited.
        "z-index" => match comps {
            [Component::Keyword(k)] if k.eq_ignore_ascii_case("auto") => {
                style.z_index = None;
            }
            [Component::Number(n)] if n.fract() == 0.0 => {
                style.z_index = Some(*n as i32);
            }
            _ => {}
        },

        // masking + backdrop-filter (E21-M3; E47-M3 multi-layer)
        "mask-image" => {
            let images = split_layers(comps).into_iter().filter_map(|g| parse_one_mask_image(g, u));
            style.mask = images.map(MaskSpec::new).collect();
            lay_mask(style);
        }
        "mask-mode" => {
            let vals = split_layers(comps).into_iter().map(|g| mask_keywords(g).0).collect();
            set_mask_list(style, |l| &mut l.mode, vals);
        }
        "mask-composite" => {
            let vals = split_layers(comps).into_iter().map(|g| mask_keywords(g).1).collect();
            set_mask_list(style, |l| &mut l.composite, vals);
        }
        "mask-size" => {
            let vals = parse_bg_size_list(comps, em_basis, rem, vp);
            set_mask_list(style, |l| &mut l.layer.size, vals);
        }
        "mask-position" => {
            let vals = parse_bg_position_list(comps, em_basis, rem, vp);
            set_mask_list(style, |l| &mut l.layer.position, vals);
        }
        "mask-repeat" => {
            set_mask_list(style, |l| &mut l.layer.repeat, parse_bg_repeat_list(comps));
        }
        "mask-origin" => {
            set_mask_list(style, |l| &mut l.layer.origin, parse_bg_box_list(comps));
        }
        "mask-clip" => {
            set_mask_list(style, |l| &mut l.layer.clip, parse_bg_box_list(comps));
        }
        "mask" => {
            style.mask.clear();
            let mut lists = MaskLists::default();
            for g in split_layers(comps) {
                // Without an image, the lists are for those of a later `mask-image`.
                let image = parse_one_mask_image(g, u);
                let mut spec = MaskSpec::new(image.unwrap_or_else(|| BgImage::Url(String::new())));
                apply_bg_shorthand_layer(&mut spec.layer, g, em_basis, rem, vp);
                (spec.mode, spec.composite) = mask_keywords(g);
                lists.layer.push(&spec.layer);
                lists.mode.push(spec.mode);
                lists.composite.push(spec.composite);
                if !matches!(&spec.layer.image, BgImage::Url(u) if u.is_empty()) {
                    style.mask.push(spec);
                }
            }
            style.mask_lists = Some(Box::new(lists));
        }
        "backdrop-filter" => {
            if let Some(f) = parse_filter(comps, style.color) {
                style.backdrop_filter = f;
            }
        }

        // replaced-content fitting (E15-M1).
        "object-fit" => {
            if let Some(f) = object_fit_of(comps) {
                style.object_fit = f;
            }
        }
        "object-position" => {
            if let Some(p) = parse_position(comps, em_basis, rem, vp) {
                style.object_position = p;
            }
        }
        // E215-M6: of an element: the image it is replaced by. (That of a pseudo-element is
        // read with its counters.)
        "content" => {
            let image = if let [c] = comps { image_url(c) } else { None };
            style.content = image.map_or(Content::Normal, Content::Url);
        }
        // E215-M2
        "object-view-box" => {
            if matches!(comps, [Component::Keyword(k)] if k.eq_ignore_ascii_case("none")) {
                style.object_view_box = None;
            } else if let Some(shape @ ClipShape::Inset { .. }) = parse_clip_path(comps, u) {
                style.object_view_box = Some(Box::new(shape));
            }
        }
        "image-rendering" => {
            if let Some(r) = image_rendering_of(comps) {
                style.image_rendering = r;
            }
        }
        // E108-M9
        "image-orientation" => match comps {
            [Component::Keyword(k)] if k.eq_ignore_ascii_case("none") => style.image_orientation_none = true,
            [Component::Keyword(k)] if k.eq_ignore_ascii_case("from-image") => style.image_orientation_none = false,
            _ => {}
        },

        // E53-M3: `quotes: <string> <string> [<string> <string>]* | none | auto`.
        "quotes" => {
            if let Some(q) = parse_quotes(comps) {
                style.quotes = q;
            }
        }
        // CSS counters (E16-M1). `none` clears; otherwise `<name> [<int>]` pairs.
        "counter-reset" => {
            style.counter_reset = parse_counter_list(comps, 0);
        }
        "counter-increment" => {
            style.counter_increment = parse_counter_list(comps, 1);
        }
        "counter-set" => {
            style.counter_set = parse_counter_list(comps, 0); // E105-M5
        }

        // animation (E17-M1; E59-M1 comma-lists). Each longhand is a comma-list
        // applied per-index, cyclically (like background/transition longhands).
        "animation-name" => apply_animation_names(style, comps, &decl.value.raw), // E59-M1
        "animation-duration" => apply_animation_times(style, comps, false), // E59-M1
        "animation-timing-function" => apply_animation_timing(style, comps), // E59-M1
        "animation-delay" => apply_animation_times(style, comps, true), // E59-M1
        "animation-iteration-count" => apply_animation_iter(style, comps), // E59-M1
        "animation-direction" => apply_animation_direction(style, comps), // E59-M1
        "animation-fill-mode" => apply_animation_fill(style, comps), // E59-M1
        // E139-M1
        "animation-play-state" => {
            let of = |c: &Component| match c {
                Component::Keyword(k) => paused_of(k),
                _ => None,
            };
            let vals: Option<Vec<bool>> = split_layers(comps).iter().map(|g| match g {
                [c] => of(c),
                _ => None,
            }).collect();
            if let Some(vals) = vals.filter(|v| !v.is_empty()) {
                for i in 0..grow_animations(style, vals.len()) {
                    style.animation[i].paused = vals[i % vals.len()];
                }
            }
        }
        "animation-composition" => {
            let vals: Option<Vec<_>> = split_layers(comps).iter().map(|g| match g {
                [Component::Keyword(k)] => crate::animate::composite_of(k),
                _ => None,
            }).collect();
            if let Some(vals) = vals.filter(|v| !v.is_empty()) {
                for i in 0..grow_animations(style, vals.len()) {
                    style.animation[i].composite = vals[i % vals.len()];
                }
            }
        }
        // E139-M2
        "transition-behavior" => {
            let vals: Option<Vec<bool>> = split_layers(comps).iter().map(|g| match g {
                [Component::Keyword(k)] => behavior_of(k),
                _ => None,
            }).collect();
            if let Some(vals) = vals.filter(|v| !v.is_empty()) {
                for i in 0..grow_transitions(style, vals.len()) {
                    style.transitions[i].discrete = vals[i % vals.len()];
                }
            }
        }
        "animation" => apply_animation_shorthand(style, comps, &decl.value.raw),

        // transitions (E17-M3). Longhands set one axis across a comma list;
        // index-matching rebuilds `style.transitions` to the longest list.
        "transition-property" => apply_transition_property(style, comps),
        "transition-duration" => apply_transition_times(style, comps, false),
        "transition-delay" => apply_transition_times(style, comps, true),
        "transition-timing-function" => apply_transition_timing(style, comps),
        "transition" => apply_transition_shorthand(style, comps),

        name => {
            // E137-M1
            let length = |c: &[Component]| as_length(c, em_basis, rem, vp);
            crate::svg::apply(style, name, comps, length, components_text);
        }
    }
    false
}

/// E84-M3: the CSS-wide keyword a declaration's whole value consists of
/// (ASCII case-insensitive), normalised to `inherit` / `initial` / `unset`.
// E205-M4: a `revert` that comes here has nothing to go back to: `unset`. E127-M2: one a
// `var()` gives is `var_wide_keyword`'s.
pub(crate) fn css_wide_keyword(decl: &Declaration) -> Option<&'static str> {
    let [Component::Keyword(k)] = decl.value.components.as_slice() else {
        return None;
    };
    // E108-M4: `color: currentColor` is the inherited colour.
    if k.eq_ignore_ascii_case("currentcolor") && decl.name == "color" {
        return Some("inherit");
    }
    ["inherit", "initial", "unset", "revert", "revert-layer", "revert-rule"]
        .into_iter()
        .find(|w| k.eq_ignore_ascii_case(w))
        .map(|w| if w.starts_with("revert") { "unset" } else { w })
}

/// E149-M2
fn copy_extra(dst: &mut ComputedStyle, src: &ComputedStyle, tags: &[[u8; 4]]) {
    tags.iter().for_each(|&tag| dst.set_font_extra(tag, src.font_extra(tag)));
}

/// E84-M3: copy every field property `name` controls from `src` to `dst` — how
/// a CSS-wide keyword is applied (`src` = the parent style for `inherit`, the
/// initial style for `initial`, `parent.inherit_from()` for `unset`). Returns
/// `false` for a name not in the table (the keyword is then ignored).
/// Must list every field the property's `apply_declaration` arm writes.
// shortcut: the per-layer list longhands (`background-repeat`, `mask-*`,
// `transition-*` …) are not in the table — see the
// `css_wide_table_covers_apply_declaration` test for the exact list.
pub(crate) fn copy_property(dst: &mut ComputedStyle, src: &ComputedStyle, name: &str) -> bool {
    // Plain fields.
    macro_rules! c {
        ($($($p:ident).+),+) => {{ $(dst.$($p).+.clone_from(&src.$($p).+);)+ }};
    }
    // A sub-field of a lazily boxed struct (`None` = all-initial).
    macro_rules! b {
        ($f:ident: $($p:tt)+) => {
            if dst.$f.is_some() || src.$f.is_some() {
                dst.$f
                    .get_or_insert_with(Default::default)
                    .$($p)+
                    .clone_from(&src.$f.clone().unwrap_or_default().$($p)+);
            }
        };
    }
    // One of the lists of `mask-*`.
    macro_rules! mask {
        ($($p:ident).+) => {
            if dst.mask_lists.is_some() || src.mask_lists.is_some() {
                let list = src.mask_lists.as_ref().map(|l| l.$($p).+.clone());
                dst.mask_lists.get_or_insert_default().$($p).+ = list.unwrap_or_default();
                lay_mask(dst);
            }
        };
    }
    // A flow-relative side / size: each style maps it to its own physical field.
    macro_rules! side {
        ($fam:ident, $inline:expr, $start:expr) => {
            copy_slot(dst, src, |s| side_slot(s, Fam::$fam, $inline, $start))
        };
    }
    macro_rules! size {
        ($kind:ident, $inline:expr) => {
            copy_slot(dst, src, |s| size_slot(s, SizeKind::$kind, $inline))
        };
    }
    crate::kept::copy(dst, src, name); // E200-M1
    match name {
        // `all` resets everything but custom properties, `direction` and
        // `unicode-bidi` (excluded per spec).
        "all" => {
            // E93-M4: propagated decorations are not a property either.
            let keep = (
                dst.custom_props.clone(),
                dst.direction,
                dst.unicode_bidi,
                dst.text_decoration_propagated,
                (dst.dark, dst.normal_dark), // E149-M5: `cascade::apply_scheme`
            );
            dst.clone_from(src);
            (
                dst.custom_props,
                dst.direction,
                dst.unicode_bidi,
                dst.text_decoration_propagated,
                (dst.dark, dst.normal_dark),
            ) = keep;
        }
        "display" => c!(display, grid_lanes, list_item, ruby, webkit_box),
        "width" => {
            c!(width);
            b!(anchor: size_w);
        }
        "height" => {
            c!(height);
            b!(anchor: size_h);
        }
        "box-sizing" => c!(box_sizing),
        "vertical-align" => c!(vertical_align),
        "aspect-ratio" => c!(aspect_ratio, aspect_ratio_auto),
        "will-change" => c!(will_change_cb, will_change_root),
        "view-transition-name" => c!(view_transition_named),
        "min-width" => c!(min_width),
        "min-height" => c!(min_height),
        "max-width" => c!(max_width),
        "max-height" => c!(max_height),
        "margin-top" => c!(margin_top),
        "margin-right" => c!(margin_right),
        "margin-bottom" => c!(margin_bottom),
        "margin-left" => c!(margin_left),
        "margin" => c!(margin_top, margin_right, margin_bottom, margin_left),
        "padding-top" => c!(padding_top),
        "padding-right" => c!(padding_right),
        "padding-bottom" => c!(padding_bottom),
        "padding-left" => c!(padding_left),
        "padding" => c!(padding_top, padding_right, padding_bottom, padding_left),
        "color" => c!(color),
        "color-scheme" => c!(dark, normal_dark),
        "background-color" => c!(background_color),
        "background-image" => c!(background_layers, background_lists),
        "background" => c!(background_color, background_layers, background_lists, background_color_clip),
        "border-radius" => c!(border_radius, border_radius_pct, border_radius_v),
        "border-image-source" => b!(border_image: source),
        "border-image-slice" => b!(border_image: slice),
        "border-image-repeat" => b!(border_image: repeat),
        "border-image-width" => b!(border_image: width),
        "border-image-outset" => b!(border_image: outset),
        "border-image" => c!(border_image),
        "offset-path" => b!(offset: path),
        "offset-anchor" => b!(offset: anchor),
        "offset-distance" => b!(offset: distance),
        "offset-rotate" => b!(offset: rotate),
        "offset" => c!(offset),
        "box-shadow" => c!(box_shadow),
        "text-shadow" => c!(text_shadow),
        "outline-width" => c!(outline.width),
        "outline-style" => c!(outline.style, outline.auto),
        "outline-color" => c!(outline.color),
        "outline-offset" => c!(outline.offset),
        "outline" => c!(outline.width, outline.style, outline.color, outline.auto),
        "opacity" => c!(opacity),
        "font-size" => c!(font_size, font_size_absolute),
        "font" => {
            // E149-M2: it does not reset `font-synthesis`.
            let keep = [NO_OBLIQUE, NO_BOLD, NO_SMALL_CAPS].map(|tag| (tag, dst.font_extra(tag)));
            c!(
            font_size,
            font_size_absolute,
            font_weight,
            font_style,
            line_height,
            font_family,
            font_feature_settings,
            font_kerning,
            font_variant_caps,
            font_variant_ligatures,
            font_variant_numeric,
            font_variation_settings
            );
            keep.into_iter().for_each(|(tag, v)| dst.set_font_extra(tag, v));
        }
        "font-weight" => c!(font_weight),
        "font-style" => {
            c!(font_style);
            copy_extra(dst, src, &[FONT_SLANT]);
        }
        "font-stretch" => copy_extra(dst, src, &[FONT_STRETCH]),
        "font-size-adjust" => copy_extra(dst, src, &[SIZE_ADJUST]),
        "font-optical-sizing" => copy_extra(dst, src, &[NO_OPTICAL_SIZE]),
        "font-synthesis-style" => copy_extra(dst, src, &[NO_OBLIQUE]),
        "font-synthesis-small-caps" => copy_extra(dst, src, &[NO_SMALL_CAPS]),
        "font-synthesis-weight" => copy_extra(dst, src, &[NO_BOLD]),
        "font-synthesis" => copy_extra(dst, src, &[NO_OBLIQUE, NO_BOLD, NO_SMALL_CAPS]),
        "line-height" => c!(line_height),
        "text-align" => c!(text_align),
        "text-align-last" => c!(text_align_last),
        "margin-trim" => c!(margin_trim),
        "text-box" => c!(text_box_trim, text_box_edge),
        "text-box-trim" => c!(text_box_trim),
        "text-box-edge" => c!(text_box_edge),
        "text-indent" => c!(text_indent, text_indent_on),
        "text-justify" => c!(text_justify),
        "font-family" => c!(font_family),
        "font-feature-settings" => c!(font_feature_settings),
        "font-kerning" => c!(font_kerning),
        "font-variant-caps" => c!(font_variant_caps),
        "font-variant-ligatures" => c!(font_variant_ligatures),
        "font-variant-numeric" => c!(font_variant_numeric),
        "font-variant-east-asian" => c!(font_variant_east_asian),
        "font-variant" => c!(
            font_variant_caps,
            font_variant_ligatures,
            font_variant_numeric,
            font_variant_east_asian
        ),
        "font-variation-settings" => dst.set_font_axes(src.font_variations()),
        "direction" => c!(direction),
        "unicode-bidi" => c!(unicode_bidi),
        "letter-spacing" => c!(letter_spacing),
        "word-spacing" => c!(word_spacing),
        "initial-letter" => c!(initial_letter),
        "text-transform" => c!(text_transform),
        // E200-M2
        "white-space" => {
            dst.white_space = src.white_space;
            set_wrap(dst, no_wrap(src));
        }
        "white-space-collapse" => {
            let nowrap = no_wrap(dst);
            dst.white_space = src.white_space;
            set_wrap(dst, nowrap);
        }
        "text-wrap-mode" => set_wrap(dst, no_wrap(src)),
        "text-wrap" => {
            dst.text_wrap = src.text_wrap;
            set_wrap(dst, no_wrap(src));
        }
        "word-break" => c!(word_break),
        "line-break" => c!(line_break),
        "text-spacing-trim" => c!(text_spacing_trim),
        "overflow-wrap" => c!(overflow_wrap),
        "tab-size" => c!(tab_size),
        "hyphens" => c!(hyphens),
        "hyphenate-character" => c!(hyphenate_character),
        "hanging-punctuation" => c!(hanging_punctuation_first),
        "text-wrap-style" => c!(text_wrap),
        "-webkit-line-clamp" | "line-clamp" => c!(line_clamp),
        "max-lines" => (dst.line_clamp.lines, dst.line_clamp.by_height) = (src.line_clamp.lines, src.line_clamp.by_height),
        "block-ellipsis" => dst.line_clamp.ellipsis = src.line_clamp.ellipsis.clone(),
        "continue" => dst.line_clamp.how = src.line_clamp.how,
        "-webkit-box-orient" => c!(box_orient_vertical),
        "perspective" => b!(space: perspective),
        "perspective-origin" => b!(space: perspective_origin),
        "transform-box" => b!(space: transform_box),
        "writing-mode" => c!(writing_mode),
        "text-orientation" => c!(text_orientation),
        "container-type" => c!(container_type, container_scroll),
        "container-name" => c!(container_name),
        "container" => c!(container_type, container_scroll, container_name),
        "content-visibility" => c!(content_visibility),
        "contain" => c!(contain_size, contain_inline_size, contain_layout, contain_paint, contain_style),
        "clip-path" => c!(clip_path, clip_geometry_box),
        "clip" => c!(clip),
        "shape-outside" => c!(shape_outside),
        "shape-margin" => c!(shape_margin),
        "shape-image-threshold" => c!(shape_image_threshold),
        "margin-inline-start" => side!(Margin, true, true),
        "margin-inline-end" => side!(Margin, true, false),
        "margin-block-start" => side!(Margin, false, true),
        "margin-block-end" => side!(Margin, false, false),
        "margin-inline" => {
            side!(Margin, true, true);
            side!(Margin, true, false);
        }
        "margin-block" => {
            side!(Margin, false, true);
            side!(Margin, false, false);
        }
        "padding-inline-start" => side!(Padding, true, true),
        "padding-inline-end" => side!(Padding, true, false),
        "padding-block-start" => side!(Padding, false, true),
        "padding-block-end" => side!(Padding, false, false),
        "padding-inline" => {
            side!(Padding, true, true);
            side!(Padding, true, false);
        }
        "padding-block" => {
            side!(Padding, false, true);
            side!(Padding, false, false);
        }
        "inset-inline-start" => side!(Inset, true, true),
        "inset-inline-end" => side!(Inset, true, false),
        "inset-block-start" => side!(Inset, false, true),
        "inset-block-end" => side!(Inset, false, false),
        "inset-inline" => {
            side!(Inset, true, true);
            side!(Inset, true, false);
        }
        "inset-block" => {
            side!(Inset, false, true);
            side!(Inset, false, false);
        }
        "inline-size" => size!(Main, true),
        "block-size" => size!(Main, false),
        "min-inline-size" => size!(Min, true),
        "min-block-size" => size!(Min, false),
        "max-inline-size" => size!(Max, true),
        "max-block-size" => size!(Max, false),
        // E107-M5
        "inset" => {
            c!(top, right, bottom, left);
            b!(anchor: sides);
        }
        "border-top-left-radius" => copy_corner(dst, src, 0),
        "border-top-right-radius" => copy_corner(dst, src, 1),
        "border-bottom-right-radius" => copy_corner(dst, src, 2),
        "border-bottom-left-radius" => copy_corner(dst, src, 3),
        "border-start-start-radius" => copy_corner(dst, src, logical_corner(dst, true, true)),
        "border-start-end-radius" => copy_corner(dst, src, logical_corner(dst, true, false)),
        "border-end-start-radius" => copy_corner(dst, src, logical_corner(dst, false, true)),
        "border-end-end-radius" => copy_corner(dst, src, logical_corner(dst, false, false)),
        "cursor" => c!(cursor),
        "user-select" => c!(user_select),
        "touch-action" => c!(touch_action),
        "text-decoration-line" => c!(text_decoration_line),
        "text-decoration" => {
            c!(
                text_decoration_line,
                text_decoration_color,
                text_decoration_style,
                text_decoration_thickness
            )
        }
        "text-decoration-color" => c!(text_decoration_color),
        "text-decoration-style" => c!(text_decoration_style),
        "text-decoration-thickness" => c!(text_decoration_thickness),
        "text-underline-offset" => c!(text_underline_offset),
        "text-underline-position" => c!(text_underline_position),
        "text-decoration-skip-ink" => c!(text_decoration_skip_ink),
        "text-emphasis-style" => c!(text_emphasis),
        "text-emphasis-color" => c!(text_emphasis_color),
        "text-emphasis-position" => c!(text_emphasis_over, text_emphasis_right),
        "text-emphasis" => c!(text_emphasis, text_emphasis_color),
        "accent-color" => c!(accent_color),
        "appearance" => c!(appearance_none, appearance_textfield),
        "caret-color" => c!(caret_color),
        "pointer-events" => c!(pointer_events),
        "visibility" => c!(visibility),
        "list-style-type" => c!(list_style_type, list_style_custom),
        "list-style-position" => c!(list_style_position),
        "list-style-image" => c!(list_style_image),
        "list-style" => {
            c!(
                list_style_type,
                list_style_custom,
                list_style_position,
                list_style_image
            )
        }
        "position" => c!(position),
        "float" => c!(float),
        "clear" => c!(clear),
        "overflow" => c!(overflow),
        "overflow-x" => c!(overflow.x),
        "overflow-y" => c!(overflow.y),
        "overflow-block" | "overflow-inline" => {
            let x = (name == "overflow-inline") != dst.writing_mode.is_vertical();
            let o = &mut dst.overflow;
            if x { o.x = src.overflow.x } else { o.y = src.overflow.y }
        }
        "overflow-clip-margin" => c!(overflow_clip_margin),
        "text-overflow" => c!(text_overflow),
        "scrollbar-width" => c!(scrollbar_width),
        "scrollbar-gutter" => c!(scrollbar_gutter),
        "scrollbar-color" => c!(scrollbar_color),
        "scroll-snap-type" => b!(scroll_snap: snap_type),
        "scroll-snap-align" => b!(scroll_snap: snap_align),
        "scroll-snap-stop" => b!(scroll_snap: always),
        "scroll-behavior" => b!(scroll_snap: behavior),
        "scroll-padding-top" => b!(scroll_inset: padding[0]),
        "scroll-padding-right" => b!(scroll_inset: padding[1]),
        "scroll-padding-bottom" => b!(scroll_inset: padding[2]),
        "scroll-padding-left" => b!(scroll_inset: padding[3]),
        "scroll-padding" => b!(scroll_inset: padding),
        "scroll-margin-top" => b!(scroll_inset: margin[0]),
        "scroll-margin-right" => b!(scroll_inset: margin[1]),
        "scroll-margin-bottom" => b!(scroll_inset: margin[2]),
        "scroll-margin-left" => b!(scroll_inset: margin[3]),
        "scroll-margin" => b!(scroll_inset: margin),
        "top" => {
            c!(top);
            b!(anchor: sides[0]);
        }
        "right" => {
            c!(right);
            b!(anchor: sides[1]);
        }
        "bottom" => {
            c!(bottom);
            b!(anchor: sides[2]);
        }
        "left" => {
            c!(left);
            b!(anchor: sides[3]);
        }
        "anchor-name" => b!(anchor: name),
        "position-anchor" => b!(anchor: default_anchor),
        "position-area" | "inset-area" => b!(anchor: position_area),
        "position-try" | "position-try-fallbacks" => {
            b!(anchor: try_flip_block);
            b!(anchor: try_flip_inline);
        }
        "flex-direction" => c!(flex_direction),
        "flex-wrap" => c!(flex_wrap),
        "flex-flow" => c!(flex_direction, flex_wrap), // E107-M5
        "order" => c!(order),                         // E107-M5
        "justify-content" => c!(justify_content, justify_content_safe),
        "align-items" => c!(align_items),
        "align-self" => c!(align_self, align_self_safe),
        "flex-grow" => c!(flex_grow),
        "flex-shrink" => c!(flex_shrink),
        "flex-basis" => c!(flex_basis),
        "flex" => c!(flex_grow, flex_shrink, flex_basis),
        "row-gap" => c!(row_gap),
        "column-gap" => c!(column_gap),
        "gap" => c!(row_gap, column_gap),
        "column-count" => c!(column_count),
        "column-width" => c!(column_width),
        "column-height" => c!(column_height),
        "column-wrap" => c!(column_wrap),
        "column-span" => c!(column_span),
        "column-fill" => c!(column_fill),
        "break-before" | "page-break-before" | "-webkit-column-break-before" => {
            dst.breaks.0 = src.breaks.0
        }
        "break-after" | "page-break-after" | "-webkit-column-break-after" => {
            dst.breaks.1 = src.breaks.1
        }
        "break-inside" | "page-break-inside" | "-webkit-column-break-inside" => {
            dst.breaks.2 = src.breaks.2
        }
        "orphans" => c!(orphans),
        "widows" => c!(widows),
        "columns" => c!(column_count, column_width, column_height, column_wrap),
        n if crate::gap_rules::is(n) => crate::gap_rules::copy(dst, src, n), // E214-M1
        "border-spacing" => c!(border_spacing),
        "border-collapse" => c!(border_collapse),
        "table-layout" => c!(table_layout),
        "caption-side" => c!(caption_side),
        "empty-cells" => c!(hide_empty_cells), // E108-M7
        "grid-template-columns" => {
            c!(
                grid_template_columns,
                grid_template_columns_autorepeat,
                grid_column_names,
                subgrid_columns
            )
        }
        "grid-template-rows" => {
            c!(
                grid_template_rows,
                grid_template_rows_autorepeat,
                grid_row_names,
                subgrid_rows
            )
        }
        "grid-column" => c!(grid_column),
        "grid-row" => c!(grid_row),
        "grid-column-start" => c!(grid_column.start),
        "grid-column-end" => c!(grid_column.end),
        "grid-row-start" => c!(grid_row.start),
        "grid-row-end" => c!(grid_row.end),
        "justify-items" => c!(justify_items),
        "justify-self" => c!(justify_self, justify_self_safe),
        "align-content" => c!(align_content, align_content_safe),
        "place-content" => c!(align_content, align_content_safe, justify_content, justify_content_safe),
        "place-items" => c!(align_items, justify_items),
        "place-self" => c!(align_self, align_self_safe, justify_self, justify_self_safe),
        "grid-template-areas" => c!(grid_template_areas),
        "grid-area" => c!(grid_column, grid_row),
        // E107-M5
        "grid-template" => c!(
            grid_template_rows,
            grid_template_rows_autorepeat,
            grid_row_names,
            grid_template_columns,
            grid_template_columns_autorepeat,
            grid_column_names,
            grid_template_areas,
            subgrid_columns,
            subgrid_rows
        ),
        // E108-M7
        "grid" => c!(
            grid_template_rows,
            grid_template_rows_autorepeat,
            grid_row_names,
            grid_template_columns,
            grid_template_columns_autorepeat,
            grid_column_names,
            grid_template_areas,
            subgrid_columns,
            subgrid_rows,
            grid_auto_rows,
            grid_auto_columns,
            grid_auto_flow_dense,
            grid_auto_flow_column
        ),
        "grid-auto-flow" => c!(grid_auto_flow_dense, grid_auto_flow_column),
        "fit-tolerance" | "flow-tolerance" => c!(fit_tolerance),
        "grid-lanes-direction" => c!(grid_lanes_direction),
        "grid-lanes-pack" => c!(grid_lanes_dense),
        "grid-auto-columns" => c!(grid_auto_columns),
        "grid-auto-rows" => c!(grid_auto_rows),
        "transform" => {
            c!(transform);
            dst.transform_declared = true; // E148-M4
        }
        "transform-origin" => {
            c!(transform_origin, transform_origin_declared);
            b!(space: origin_z);
        }
        "translate" => {
            b!(individual_transform: translate);
            b!(individual_transform: translate_z);
        }
        "rotate" => {
            b!(individual_transform: rotate);
            b!(individual_transform: rotate_axis);
        }
        "scale" => {
            b!(individual_transform: scale);
            b!(individual_transform: scale_z);
        }
        "transform-style" => c!(transform_style_preserve3d),
        "backface-visibility" => c!(backface_visibility_hidden),
        "filter" => c!(filter),
        "mix-blend-mode" => c!(mix_blend_mode),
        "background-blend-mode" => c!(background_blend_mode),
        "isolation" => c!(isolation),
        "z-index" => c!(z_index),
        "mask" => c!(mask, mask_lists),
        // E200-M2
        "mask-image" => {
            dst.mask = src.mask.clone();
            if !dst.mask.is_empty() {
                dst.mask_lists.get_or_insert_default(); // not laid as the lists of `src` say
            }
            lay_mask(dst);
        }
        "mask-size" => mask!(layer.size),
        "mask-position" => mask!(layer.position),
        "mask-repeat" => mask!(layer.repeat),
        "mask-origin" => mask!(layer.origin),
        "mask-clip" => mask!(layer.clip),
        "mask-mode" => mask!(mode),
        "mask-composite" => mask!(composite),
        "backdrop-filter" => c!(backdrop_filter),
        "object-fit" => c!(object_fit),
        "object-position" => c!(object_position),
        "object-view-box" => c!(object_view_box),
        "content" => c!(content),
        "image-rendering" => c!(image_rendering),
        "image-orientation" => c!(image_orientation_none),
        "quotes" => c!(quotes),
        "counter-reset" => c!(counter_reset),
        "counter-increment" => c!(counter_increment),
        "counter-set" => c!(counter_set),
        "animation" => c!(animation),
        "transition" => c!(transitions),
        // E139-M3
        "background-size" => {
            let lists = src.background_lists.as_deref();
            let from = lists.map(|l| l.size.clone()).filter(|l| !l.is_empty());
            set_background_list(dst, |l| &mut l.size, from.unwrap_or(vec![BgSize::Auto]));
        }
        "background-position" | "background-position-x" | "background-position-y" => {
            let initial = (LengthPct::Percent(0.0), LengthPct::Percent(0.0));
            let lists = src.background_lists.as_deref();
            let mut was = dst.background_lists.as_ref().map_or(Vec::new(), |l| l.position.clone());
            // As long as the axis that stays needs it.
            let other = |p: &(LengthPct, LengthPct)| if name.ends_with('x') { p.1 } else { p.0 };
            if was.iter().all(|p| other(p) == other(&was[0])) {
                was.truncate(1);
            }
            let from = lists.map_or(Vec::new(), |l| l.position.clone());
            let at = |l: &[(LengthPct, LengthPct)], i: usize| match l.len() {
                0 => initial,
                n => l[i % n],
            };
            let one = |i| match name {
                "background-position-x" => (at(&from, i).0, at(&was, i).1),
                "background-position-y" => (at(&was, i).0, at(&from, i).1),
                _ => at(&from, i),
            };
            let both = name == "background-position";
            let n = if both { from.len() } else { from.len().max(was.len()) };
            set_background_list(dst, |l| &mut l.position, (0..n.max(1)).map(one).collect());
        }
        // E139-M6: one list of each.
        _ if name.starts_with("animation-") => {
            macro_rules! list {
                ($f:ident) => {{
                    let all: Vec<_> = src.animation.iter().map(|a| a.$f.clone()).collect();
                    let all = if all.is_empty() { vec![Animation::default().$f] } else { all };
                    let of = dst.animation.iter_mut().zip(all.iter().cycle());
                    of.for_each(|(a, v)| a.$f = v.clone());
                    if dst.animation.len() < all.len() && !src.animation.is_empty() {
                        for i in 0..grow_animations(dst, all.len()) {
                            dst.animation[i].$f = all[i % all.len()].clone();
                        }
                    }
                }};
            }
            match name {
                "animation-name" => list!(name),
                "animation-duration" => list!(duration_s),
                "animation-timing-function" => list!(timing),
                "animation-delay" => list!(delay_s),
                "animation-iteration-count" => list!(iteration_count),
                "animation-direction" => list!(direction),
                "animation-fill-mode" => list!(fill_mode),
                "animation-play-state" => list!(paused),
                "animation-composition" => list!(composite),
                _ => return false,
            }
        }
        _ => return copy_border(dst, src, name),
    }
    true
}

/// E87-M2: copy the parts a `border*` property sets on each of its sides.
fn copy_border(dst: &mut ComputedStyle, src: &ComputedStyle, name: &str) -> bool {
    let Some((sides, part)) = border_sides(dst, name) else {
        return false;
    };
    let widths = [
        src.border_top_width,
        src.border_right_width,
        src.border_bottom_width,
        src.border_left_width,
    ];
    for i in sides {
        if matches!(part, "" | "width") {
            *border_width_mut(dst, i) = widths[i];
        }
        if matches!(part, "" | "style") {
            dst.border_style[i] = src.border_style[i];
        }
        if matches!(part, "" | "color") {
            dst.border_color[i] = src.border_color[i];
            dst.border_current[i] = src.border_current[i]; // E139-M8
        }
    }
    true
}

/// E84-M3: copy one flow-relative slot from `src` to `dst`.
fn copy_slot(
    dst: &mut ComputedStyle,
    src: &ComputedStyle,
    slot: impl Fn(&mut ComputedStyle) -> &mut Length,
) {
    // shortcut: clones `src` to reuse the `&mut` slot accessors; add read-only
    // accessors if CSS-wide keywords on logical properties ever get hot.
    let v = slot(&mut src.clone()).clone();
    *slot(dst) = v;
}

/// The physical field a flow-relative side maps to in `style` (E84-M3).
fn side_slot(style: &mut ComputedStyle, fam: Fam, inline_axis: bool, start: bool) -> &mut Length {
    let phys = map_side(style.writing_mode, style.direction, inline_axis, start);
    logical_slot(style, fam, phys)
}

/// The physical field a flow-relative size maps to in `style` (E84-M3).
fn size_slot(style: &mut ComputedStyle, kind: SizeKind, inline_axis: bool) -> &mut Length {
    match (kind, inline_axis != style.writing_mode.is_vertical()) {
        (SizeKind::Main, true) => &mut style.width,
        (SizeKind::Main, false) => &mut style.height,
        (SizeKind::Min, true) => &mut style.min_width,
        (SizeKind::Min, false) => &mut style.min_height,
        (SizeKind::Max, true) => &mut style.max_width,
        (SizeKind::Max, false) => &mut style.max_height,
    }
}

/// First `Keyword`/`Color`-free ident in a list (animation-name reads a bare
/// custom-ident; named-color keywords arrive as `Color`, so this never returns
/// them).
fn first_ident(comps: &[Component]) -> Option<String> {
    comps.iter().find_map(|c| match c {
        Component::Keyword(k) => Some(k.clone()),
        _ => None,
    })
}

/// A single `<time>` (s/ms) → seconds. A bare `0` is `0s`.
fn single_time(comps: &[Component]) -> Option<f32> {
    match comps {
        [Component::Dimension { value, unit }] => match unit.as_str() {
            "s" => Some(*value),
            "ms" => Some(*value / 1000.0),
            _ => None,
        },
        [Component::Number(n)] if *n == 0.0 => Some(0.0),
        // E108-M3: `calc(4s + 1ms)`, in seconds.
        // shortcut: a unitless number in it is taken as seconds, upgrade when calc
        // knows time types.
        [Component::Function { name, raw_args }] if crate::calc::is_math_fn(name) => {
            crate::calc::eval_number(name, &in_seconds(raw_args), 16.0, 16.0, Viewport::default())
        }
        _ => None,
    }
}

/// E108-M3: `4s + 1ms` → `4 + 0.001`.
fn in_seconds(raw: &str) -> String {
    let word = |c: Option<char>| c.is_some_and(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    let mut out = String::new();
    let mut rest = raw;
    while let Some(c) = rest.chars().next() {
        let digits = rest.find(|c: char| !(c.is_ascii_digit() || c == '.')).unwrap_or(rest.len());
        if digits == 0 || word(out.chars().last()) {
            out.push(c);
            rest = &rest[c.len_utf8()..];
            continue;
        }
        let n: f32 = rest[..digits].parse().unwrap_or(0.0);
        let after = &rest[digits..];
        let (v, used) = match after {
            a if a.starts_with("ms") && !word(a[2..].chars().next()) => (n / 1000.0, 2),
            a if a.starts_with('s') && !word(a[1..].chars().next()) => (n, 1),
            _ => (n, 0),
        };
        out += &v.to_string();
        rest = &after[used..];
    }
    out
}

/// `animation-iteration-count`: a `<number>` or `infinite`.
fn iteration_count_of(comps: &[Component]) -> Option<f32> {
    match comps {
        [Component::Number(n)] => Some(n.max(0.0)),
        [Component::Keyword(k)] if k.eq_ignore_ascii_case("infinite") => Some(f32::INFINITY),
        _ => None,
    }
}

fn anim_direction_of(comps: &[Component]) -> Option<AnimDirection> {
    match comps {
        [Component::Keyword(k)] => match k.to_ascii_lowercase().as_str() {
            "normal" => Some(AnimDirection::Normal),
            "reverse" => Some(AnimDirection::Reverse),
            "alternate" => Some(AnimDirection::Alternate),
            "alternate-reverse" => Some(AnimDirection::AlternateReverse),
            _ => None,
        },
        _ => None,
    }
}

fn anim_fill_mode_of(comps: &[Component]) -> Option<AnimFillMode> {
    match comps {
        [Component::Keyword(k)] => match k.to_ascii_lowercase().as_str() {
            "none" => Some(AnimFillMode::None),
            "forwards" => Some(AnimFillMode::Forwards),
            "backwards" => Some(AnimFillMode::Backwards),
            "both" => Some(AnimFillMode::Both),
            _ => None,
        },
        _ => None,
    }
}

/// True if a keyword is a `animation-direction`/`fill-mode`/`infinite` keyword
/// (so the `animation` shorthand can classify it instead of treating it as the
/// name).
fn is_anim_keyword(k: &str) -> bool {
    matches!(
        k.to_ascii_lowercase().as_str(),
        "normal"
            | "reverse"
            | "alternate"
            | "alternate-reverse"
            | "none"
            | "forwards"
            | "backwards"
            | "both"
            | "infinite"
            | "running"
            | "paused"
    )
}

/// `animation-timing-function`: a named preset, `cubic-bezier(...)`, or
/// `steps(...)`. Returns `None` for anything unrecognized.
fn parse_easing(comps: &[Component]) -> Option<Easing> {
    match comps {
        [Component::Keyword(k)] => easing_keyword(k),
        [Component::Function { name, raw_args }] => parse_easing_function(name, raw_args),
        _ => None,
    }
}

/// Named easing presets → their cubic-bezier control points (E17-M1).
fn easing_keyword(k: &str) -> Option<Easing> {
    match k.to_ascii_lowercase().as_str() {
        "linear" => Some(Easing::Linear),
        "ease" => Some(Easing::CubicBezier(0.25, 0.1, 0.25, 1.0)),
        "ease-in" => Some(Easing::CubicBezier(0.42, 0.0, 1.0, 1.0)),
        "ease-out" => Some(Easing::CubicBezier(0.0, 0.0, 0.58, 1.0)),
        "ease-in-out" => Some(Easing::CubicBezier(0.42, 0.0, 0.58, 1.0)),
        "step-start" => Some(Easing::Steps(1, JumpTerm::Start)),
        "step-end" => Some(Easing::Steps(1, JumpTerm::End)),
        _ => None,
    }
}

/// Parse a `cubic-bezier(...)`/`steps(...)` easing function from its name and
/// raw arguments.
fn parse_easing_function(name: &str, raw_args: &str) -> Option<Easing> {
    let lower = name.to_ascii_lowercase();
    if lower == "cubic-bezier" {
        let nums: Vec<f32> = raw_args
            .split(',')
            .filter_map(|s| s.trim().parse::<f32>().ok())
            .collect();
        if nums.len() == 4 {
            return Some(Easing::CubicBezier(nums[0], nums[1], nums[2], nums[3]));
        }
        None
    } else if lower == "steps" {
        let mut parts = raw_args.split(',');
        let n: u32 = parts.next()?.trim().parse::<u32>().ok()?;
        // E59-M2: jump-start/jump-end/jump-both/jump-none plus start/end aliases.
        let term = match parts.next().map(|s| s.trim().to_ascii_lowercase()) {
            Some(t) if t == "jump-start" || t == "start" => JumpTerm::Start,
            Some(t) if t == "jump-both" => JumpTerm::Both,
            Some(t) if t == "jump-none" => JumpTerm::None,
            // jump-end / end / any other term → End.
            _ => JumpTerm::End,
        };
        Some(Easing::Steps(n.max(1), term))
    } else if lower == "linear" {
        parse_linear_points(raw_args)
    } else {
        None
    }
}

/// Parse `linear()`'s comma-separated `<number> [<percentage>]` control points
/// into a sorted `(input, output)` list. Points with an explicit `%` set the
/// input; points without one are spread evenly across [0,1] between the
/// surrounding anchored inputs (with the first/last defaulting to 0/1). E59-M2
fn parse_linear_points(raw_args: &str) -> Option<Easing> {
    // (output, optional explicit input position in [0,1]).
    let mut entries: Vec<(f32, Option<f32>)> = Vec::new();
    for seg in raw_args.split(',') {
        let mut toks = seg.split_whitespace();
        let out: f32 = toks.next()?.parse::<f32>().ok()?;
        let input = match toks.next() {
            Some(tok) => Some(parse_percent(tok)?),
            None => None,
        };
        entries.push((out, input));
    }
    if entries.is_empty() {
        return None;
    }

    let len = entries.len();
    let mut inputs: Vec<f32> = vec![0.0; len];
    // First, place the explicit positions. Per spec the first point with no
    // explicit position defaults to 0 and the last to 1.
    for (i, (_, pos)) in entries.iter().enumerate() {
        inputs[i] = match pos {
            Some(p) => *p,
            None if i == 0 => 0.0,
            None if i == len - 1 => 1.0,
            None => f32::NAN, // filled below
        };
    }
    // Fill gaps (NaN runs) by spreading evenly between the bracketing anchors.
    let mut i = 0;
    while i < len {
        if inputs[i].is_nan() {
            let start = i;
            while i < len && inputs[i].is_nan() {
                i += 1;
            }
            // Anchor before `start` always exists (index 0 is never NaN here);
            // anchor at `i` always exists (last index is never NaN).
            let lo = inputs[start - 1];
            let hi = inputs[i];
            let count = i - start;
            for (k, slot) in inputs.iter_mut().enumerate().take(i).skip(start) {
                let step = (k - start + 1) as f32 / (count + 1) as f32;
                *slot = lo + step * (hi - lo);
            }
        } else {
            i += 1;
        }
    }
    // Inputs must be non-decreasing: clamp each to be >= the previous.
    for k in 1..len {
        if inputs[k] < inputs[k - 1] {
            inputs[k] = inputs[k - 1];
        }
    }

    let pts: Box<[(f32, f32)]> = entries
        .iter()
        .enumerate()
        .map(|(k, (out, _))| (inputs[k], *out))
        .collect();
    Some(Easing::LinearPoints(pts))
}

/// Parse a `<percentage>` token like `25%` into its `[0,1]` fraction. E59-M2
fn parse_percent(tok: &str) -> Option<f32> {
    tok.strip_suffix('%')?.trim().parse::<f32>().ok().map(|p| p / 100.0)
}

/// Grow `style.animation` to `max(existing, list_len)` entries, repeating the
/// existing shorter list CSS-style (a previously empty list seeds with
/// defaults). Returns the final length, over which the caller index-matches its
/// own value list with `i % list_len`. E59-M1
fn grow_animations(style: &mut ComputedStyle, list_len: usize) -> usize {
    // E139-M1: not past the names, if they are declared already.
    let named = style.animation.iter().any(|a| !a.name.is_empty());
    let target = if named && style.animation.len() < list_len {
        style.animation.len()
    } else {
        style.animation.len().max(list_len)
    };
    let old = style.animation.clone();
    let old_len = old.len();
    while style.animation.len() < target {
        let next = if old_len == 0 {
            Animation::default()
        } else {
            old[style.animation.len() % old_len].clone()
        };
        style.animation.push(next);
    }
    target
}

/// E139-M1: the word in item `i` of `raw` that was read as a colour: a name
/// may be `green`.
fn color_name(raw: &str, i: usize) -> Option<String> {
    let item = *crate::shorthands::commas(raw).get(i)?;
    let word = |t: &&str| !t.contains(['(', '#']) && starfish_css::parse_color(t).is_some();
    starfish_css::split_ws_top(item).into_iter().find(word).map(str::to_string)
}

/// `paused` / `running` (E139-M1).
fn paused_of(k: &str) -> Option<bool> {
    let paused = k.eq_ignore_ascii_case("paused");
    (paused || k.eq_ignore_ascii_case("running")).then_some(paused)
}

/// `allow-discrete` / `normal` (E139-M2).
fn behavior_of(k: &str) -> Option<bool> {
    let discrete = k.eq_ignore_ascii_case("allow-discrete");
    (discrete || k.eq_ignore_ascii_case("normal")).then_some(discrete)
}

/// `animation-name`: a comma-list of custom idents (E59-M1). `none` entries keep
/// the default empty name. A bare `none` (single keyword) leaves the slot
/// untouched, matching the E17 single-animation behaviour.
fn apply_animation_names(style: &mut ComputedStyle, comps: &[Component], raw: &str) {
    if let [Component::Keyword(k)] = comps {
        if k.eq_ignore_ascii_case("none") {
            style.animation.iter_mut().for_each(|a| a.name.clear()); // E139-M1
            return;
        }
    }
    let names: Vec<String> = comps
        .split(|c| matches!(c, Component::Comma))
        .enumerate()
        .map(|(i, seg)| match seg {
            [Component::Str(s)] => s.clone(), // E200-M2
            _ => first_ident(seg).or_else(|| color_name(raw, i)).unwrap_or_default(),
        })
        .collect();
    if names.is_empty() {
        return;
    }
    // E139-M1: as many animations as names, whatever the other lists have.
    style.animation.truncate(names.len());
    let n = grow_animations(style, names.len());
    for i in 0..n {
        let name = &names[i % names.len()];
        if name.eq_ignore_ascii_case("none") {
            style.animation[i].name = String::new();
        } else {
            style.animation[i].name = name.clone();
        }
    }
}

/// `animation-duration` (`delay=false`) / `animation-delay` (`delay=true`): a
/// comma-list of `<time>` (E59-M1).
fn apply_animation_times(style: &mut ComputedStyle, comps: &[Component], delay: bool) {
    let times: Vec<f32> = comps
        .split(|c| matches!(c, Component::Comma))
        .filter_map(single_time)
        .collect();
    // E139-M6: a duration is not below 0.
    if times.is_empty() || !delay && times.iter().any(|t| *t < 0.0) {
        return;
    }
    let n = grow_animations(style, times.len());
    for i in 0..n {
        let v = times[i % times.len()];
        if delay {
            style.animation[i].delay_s = v;
        } else {
            style.animation[i].duration_s = v;
        }
    }
}

/// `animation-timing-function`: a comma-list of easings (E59-M1).
fn apply_animation_timing(style: &mut ComputedStyle, comps: &[Component]) {
    let easings: Vec<Easing> = comps
        .split(|c| matches!(c, Component::Comma))
        .filter_map(parse_easing)
        .collect();
    if easings.is_empty() {
        return;
    }
    let n = grow_animations(style, easings.len());
    for i in 0..n {
        style.animation[i].timing = easings[i % easings.len()].clone(); // E59-M2: Easing not Copy
    }
}

/// `animation-iteration-count`: a comma-list of `<number>`/`infinite` (E59-M1).
fn apply_animation_iter(style: &mut ComputedStyle, comps: &[Component]) {
    let counts: Vec<f32> = comps
        .split(|c| matches!(c, Component::Comma))
        .filter_map(iteration_count_of)
        .collect();
    if counts.is_empty() {
        return;
    }
    let n = grow_animations(style, counts.len());
    for i in 0..n {
        style.animation[i].iteration_count = counts[i % counts.len()];
    }
}

/// `animation-direction`: a comma-list of direction keywords (E59-M1).
fn apply_animation_direction(style: &mut ComputedStyle, comps: &[Component]) {
    let dirs: Vec<AnimDirection> = comps
        .split(|c| matches!(c, Component::Comma))
        .filter_map(anim_direction_of)
        .collect();
    if dirs.is_empty() {
        return;
    }
    let n = grow_animations(style, dirs.len());
    for i in 0..n {
        style.animation[i].direction = dirs[i % dirs.len()];
    }
}

/// `animation-fill-mode`: a comma-list of fill-mode keywords (E59-M1).
fn apply_animation_fill(style: &mut ComputedStyle, comps: &[Component]) {
    let fills: Vec<AnimFillMode> = comps
        .split(|c| matches!(c, Component::Comma))
        .filter_map(anim_fill_mode_of)
        .collect();
    if fills.is_empty() {
        return;
    }
    let n = grow_animations(style, fills.len());
    for i in 0..n {
        style.animation[i].fill_mode = fills[i % fills.len()];
    }
}

/// Parse the `animation` shorthand (E17-M1; E59-M1 comma-list): rebuild
/// `style.animation` from a comma-separated list of layers. Per layer, classify
/// each component: 1st `<time>` = duration, 2nd = delay; an easing
/// function/keyword = timing; a number/`infinite` = iteration count;
/// direction/fill keywords set those; the remaining ident = name.
fn apply_animation_shorthand(style: &mut ComputedStyle, comps: &[Component], raw: &str) {
    let mut out: Vec<Animation> = Vec::new();
    for (i, seg) in comps.split(|c| matches!(c, Component::Comma)).enumerate() {
        let mut anim = parse_animation_layer(seg);
        if anim.name.is_empty() && seg.iter().any(|c| matches!(c, Component::Color(_))) {
            anim.name = color_name(raw, i).unwrap_or_default();
        }
        out.push(anim);
    }
    if out.is_empty() {
        return;
    }
    style.animation = out; // E59-M1
}

/// Parse one `animation` shorthand layer into an [`Animation`] (E59-M1).
fn parse_animation_layer(seg: &[Component]) -> Animation {
    let mut anim = Animation::default();
    let mut time_seen = 0;
    let mut got_iter = false;
    let mut name: Option<String> = None;

    for c in seg {
        match c {
            Component::Dimension { unit, .. } if unit == "s" || unit == "ms" => {
                if let Some(t) = single_time(std::slice::from_ref(c)) {
                    if time_seen == 0 {
                        anim.duration_s = t;
                    } else if time_seen == 1 {
                        anim.delay_s = t;
                    }
                    time_seen += 1;
                }
            }
            Component::Number(_) if !got_iter => {
                if let Some(n) = iteration_count_of(std::slice::from_ref(c)) {
                    anim.iteration_count = n;
                    got_iter = true;
                }
            }
            Component::Function {
                name: fname,
                raw_args,
            } => {
                if let Some(e) = parse_easing_function(fname, raw_args) {
                    anim.timing = e;
                }
            }
            Component::Keyword(k) => {
                if let Some(p) = paused_of(k) {
                    anim.paused = p; // E139-M1
                } else if let Some(e) = easing_keyword(k) {
                    anim.timing = e;
                } else if k.eq_ignore_ascii_case("infinite") {
                    anim.iteration_count = f32::INFINITY;
                    got_iter = true;
                } else if let Some(d) = anim_direction_of(std::slice::from_ref(c)) {
                    anim.direction = d;
                } else if !is_anim_keyword(k) {
                    // `none` (a fill/name keyword) and other anim keywords are
                    // handled above; a remaining custom ident is the name.
                    if name.is_none() {
                        name = Some(k.clone());
                    }
                }
                // `animation-fill-mode` keywords (forwards/backwards/both) and
                // `none` are also valid; classify them onto fill_mode.
                if let Some(f) = anim_fill_mode_of(std::slice::from_ref(c)) {
                    anim.fill_mode = f;
                }
            }
            _ => {}
        }
    }
    if let Some(n) = name {
        anim.name = n;
    }
    anim
}

/// `transition-property`: a comma list of idents / `all` / `none` (E17-M3).
/// `none` clears the list; otherwise each entry becomes a [`Transition`] with
/// default timing fields (later filled by index-matching longhands).
fn apply_transition_property(style: &mut ComputedStyle, comps: &[Component]) {
    if let [Component::Keyword(k)] = comps {
        if k.eq_ignore_ascii_case("none") {
            style.transitions = vec![none_transition()]; // E139-M2: not the initial `all`
            return;
        }
    }
    let mut props: Vec<TransitionProp> = Vec::new();
    for seg in comps.split(|c| matches!(c, Component::Comma)) {
        if let Some(Component::Keyword(k)) = seg.iter().find(|c| matches!(c, Component::Keyword(_)))
        {
            if k.eq_ignore_ascii_case("all") {
                props.push(TransitionProp::All);
            } else if !k.eq_ignore_ascii_case("none") {
                props.push(TransitionProp::Name(starfish_css::property_name(k)));
            }
        }
    }
    if props.is_empty() {
        return;
    }
    // E139-M2: as many as properties, whatever the other lists have.
    style.transitions.truncate(props.len());
    let n = grow_transitions(style, props.len());
    for i in 0..n {
        style.transitions[i].property = props[i].clone();
    }
}

/// `transition-duration` (`delay=false`) / `transition-delay` (`delay=true`): a
/// comma list of `<time>` (E17-M3).
fn apply_transition_times(style: &mut ComputedStyle, comps: &[Component], delay: bool) {
    let times: Vec<f32> = comps
        .split(|c| matches!(c, Component::Comma))
        .filter_map(single_time)
        .collect();
    // E139-M6: a duration is not below 0.
    if times.is_empty() || !delay && times.iter().any(|t| *t < 0.0) {
        return;
    }
    let n = grow_transitions(style, times.len());
    for i in 0..n {
        let v = times[i % times.len()];
        if delay {
            style.transitions[i].delay_s = v;
        } else {
            style.transitions[i].duration_s = v;
        }
    }
}

/// `transition-timing-function`: a comma list of easings (E17-M3).
fn apply_transition_timing(style: &mut ComputedStyle, comps: &[Component]) {
    let easings: Vec<Easing> = comps
        .split(|c| matches!(c, Component::Comma))
        .filter_map(parse_easing)
        .collect();
    if easings.is_empty() {
        return;
    }
    let n = grow_transitions(style, easings.len());
    for i in 0..n {
        style.transitions[i].timing = easings[i % easings.len()].clone(); // E59-M2: Easing not Copy
    }
}

/// Grow `style.transitions` to `max(existing, list_len)` entries, repeating the
/// existing shorter list CSS-style (a previously empty list seeds with
/// defaults). Returns the final length, over which the caller index-matches its
/// own value list with `i % list_len`.
fn grow_transitions(style: &mut ComputedStyle, list_len: usize) -> usize {
    // E139-M2: not past the properties, if they are declared already.
    let named = style.transitions.iter().any(|t| t.property != TransitionProp::All);
    let target = if named && list_len > style.transitions.len() {
        style.transitions.len()
    } else {
        style.transitions.len().max(list_len)
    };
    let old = style.transitions.clone();
    let old_len = old.len();
    while style.transitions.len() < target {
        let next = if old_len == 0 {
            default_transition()
        } else {
            old[style.transitions.len() % old_len].clone()
        };
        style.transitions.push(next);
    }
    target
}

/// The default transition entry (E17-M3): `all 0s ease 0s`.
pub(crate) fn default_transition() -> Transition {
    Transition {
        property: TransitionProp::All,
        duration_s: 0.0,
        timing: Easing::CubicBezier(0.25, 0.1, 0.25, 1.0), // `ease`
        delay_s: 0.0,
        discrete: false,
    }
}

/// `transition-property: none` (E139-M2).
fn none_transition() -> Transition {
    Transition { property: TransitionProp::Name("none".into()), ..default_transition() }
}

/// `transition` shorthand (E17-M3): a comma list of single-transition segments.
/// Per segment, the 1st `<time>` is the duration, the 2nd the delay, an easing
/// keyword/function the timing, and the remaining ident the property (`all` →
/// every property). Rebuilds `style.transitions` from scratch.
fn apply_transition_shorthand(style: &mut ComputedStyle, comps: &[Component]) {
    if let [Component::Keyword(k)] = comps {
        if k.eq_ignore_ascii_case("none") {
            style.transitions = vec![none_transition()];
            return;
        }
    }
    let mut out: Vec<Transition> = Vec::new();
    let none = |c: &Component| matches!(c, Component::Keyword(k) if k.eq_ignore_ascii_case("none"));
    // E139-M2: `none 1s` has no transition either.
    for seg in comps.split(|c| matches!(c, Component::Comma)).filter(|s| !s.iter().any(none)) {
        let mut tr = default_transition();
        let mut time_seen = 0;
        let mut prop_seen = false;
        for c in seg {
            match c {
                Component::Dimension { unit, .. } if unit == "s" || unit == "ms" => {
                    if let Some(t) = single_time(std::slice::from_ref(c)) {
                        if time_seen == 0 {
                            tr.duration_s = t;
                        } else if time_seen == 1 {
                            tr.delay_s = t;
                        }
                        time_seen += 1;
                    }
                }
                Component::Number(n) if *n == 0.0 => {
                    // a bare `0` is a `<time>`.
                    if time_seen == 0 {
                        tr.duration_s = 0.0;
                    } else if time_seen == 1 {
                        tr.delay_s = 0.0;
                    }
                    time_seen += 1;
                }
                Component::Function { name, raw_args } => {
                    if let Some(e) = parse_easing_function(name, raw_args) {
                        tr.timing = e;
                    }
                }
                Component::Keyword(k) => {
                    if let Some(d) = behavior_of(k) {
                        tr.discrete = d; // E139-M2
                    } else if let Some(e) = easing_keyword(k) {
                        tr.timing = e;
                    } else if k.eq_ignore_ascii_case("all") {
                        tr.property = TransitionProp::All;
                        prop_seen = true;
                    } else if !prop_seen {
                        tr.property = TransitionProp::Name(starfish_css::property_name(k));
                        prop_seen = true;
                    }
                }
                _ => {}
            }
        }
        out.push(tr);
    }
    if out.is_empty() {
        out.push(none_transition());
    }
    style.transitions = out;
}

/// E53-M3: parse a `quotes` value to the boxed pair list (see `ComputedStyle::
/// quotes` for the representation):
///   `auto`            → `Some(None)`  → leave the slot untouched (use UA default).
///   `none`            → `Some(Some(empty))`.
///   `"o" "c" …`       → `Some(Some(pairs))` (consecutive strings paired up).
/// A malformed value (e.g. an odd number of strings, or a non-string) → `None`
/// (the declaration is ignored, keeping the inherited/initial value).
#[allow(clippy::type_complexity)]
fn parse_quotes(comps: &[Component]) -> Option<Option<Box<Vec<(String, String)>>>> {
    if let [Component::Keyword(k)] = comps {
        if k.eq_ignore_ascii_case("auto") {
            return Some(None);
        }
        if k.eq_ignore_ascii_case("none") {
            return Some(Some(Box::new(Vec::new())));
        }
    }
    let mut strings = Vec::new();
    for c in comps {
        match c {
            Component::Str(s) => strings.push(s.clone()),
            _ => return None,
        }
    }
    if strings.is_empty() || strings.len() % 2 != 0 {
        return None;
    }
    let pairs = strings
        .chunks_exact(2)
        .map(|p| (p[0].clone(), p[1].clone()))
        .collect();
    Some(Some(Box::new(pairs)))
}

/// Parse a `counter-reset`/`counter-increment` value into `(name, value)` pairs.
/// `none` (or empty) → empty list. Otherwise read `Keyword(name)` optionally
/// followed by a `Number(n)`; a name with no number uses `default` (0 for
/// reset, 1 for increment). Non-keyword/number components end parsing.
fn parse_counter_list(comps: &[Component], default: i32) -> Vec<(String, i32)> {
    if let [Component::Keyword(k)] = comps {
        if k.eq_ignore_ascii_case("none") {
            return Vec::new();
        }
    }
    let mut out = Vec::new();
    let mut i = 0;
    while i < comps.len() {
        // A `Keyword(name)` optionally followed by a `Number`; other components
        // are skipped.
        if let Component::Keyword(name) = &comps[i] {
            let value = match comps.get(i + 1) {
                Some(Component::Number(n)) => {
                    i += 1;
                    *n as i32
                }
                _ => default,
            };
            out.push((name.clone(), value));
        }
        i += 1;
    }
    out
}

// --- E13-M2: var() substitution ---

/// True if any component is a `var()` function (the only trigger for the
/// substitution slow path).
pub(crate) fn has_var(comps: &[Component]) -> bool {
    // E42-M2: `env()` is substituted on the same slow path as `var()` so it
    // resolves anywhere a value can appear (shorthands, multi-value), not just
    // single lengths.
    // E127-M2: or in a function's arguments (`rgb(0, var(--g), 0)`).
    comps.iter().any(|c| {
        matches!(c, Component::Function { name, raw_args }
            if name == "var" || name == "env" || holds_var(raw_args))
    })
}

/// E151-M9: also `env()`: `max(12px, env(safe-area-inset-left))`.
fn holds_var(args: &str) -> bool {
    args.contains("var(") || args.contains("env(")
}

/// E42-M2: what `env(name[, fallback])` stands for. E151-M9: an inset is 0, for there
/// is no device chrome, also with a fallback; that is for names nobody defines.
fn env_value(raw_args: &str) -> Option<&str> {
    let (name, fallback) = match raw_args.split_once(',') {
        Some((n, f)) => (n.trim(), Some(f.trim())),
        None => (raw_args.trim(), None),
    };
    let inset = name.starts_with("safe-area-") || name.starts_with("keyboard-inset-");
    if inset { Some("0px") } else { fallback.filter(|f| !f.is_empty()) }
}

/// E127-M2: `comps` as CSS text again, to parse the function they are the
/// arguments of.
fn components_text(comps: &[Component]) -> String {
    let mut out = String::new();
    for c in comps {
        if !out.is_empty() && *c != Component::Comma {
            out.push(' ');
        }
        match c {
            Component::Keyword(k) | Component::Raw(k) => out.push_str(k),
            Component::Number(n) => out.push_str(&n.to_string()),
            Component::Dimension { value, unit } => out.push_str(&format!("{value}{unit}")),
            Component::Color(c) => out.push_str(&starfish_css::serialize_rgba(*c)),
            Component::Function { name, raw_args } => out.push_str(&format!("{name}({raw_args})")),
            Component::Comma => out.push(','),
            Component::Str(s) => {
                out.push_str(&format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\"")));
            }
        }
    }
    out
}

/// E127-M3: `decl` with its `var()`s substituted, `None` when one does not
/// resolve (a clone when it has none).
pub(crate) fn substitute_var_decl(
    decl: &Declaration,
    custom: &crate::custom::Values,
) -> Option<Declaration> {
    let mut d = decl.clone();
    if has_var(&decl.value.components) {
        d.value.components = substitute_vars(&decl.value.components, custom, &mut Vec::new())?;
    }
    Some(d)
}

/// E127-M2: the CSS-wide keyword a `var()` value turns into
/// (`color: var(--x, initial)`, CSS Variables §3).
pub(crate) fn var_wide_keyword(
    decl: &Declaration,
    custom: &crate::custom::Values,
) -> Option<&'static str> {
    if !has_var(&decl.value.components) {
        return None;
    }
    let mut d = decl.clone();
    d.value.components = substitute_vars(&decl.value.components, custom, &mut Vec::new())?;
    css_wide_keyword(&d)
}

/// E149-M5: whether a `color-scheme` is dark here (CSS Color Adjust 1 §2.2), `normal`
/// being so when `normal` says; `None`: it is invalid.
pub(crate) fn dark_scheme(value: &str, prefs: crate::MediaPrefs, normal: bool) -> Option<bool> {
    let words: Vec<String> = value.split_ascii_whitespace().map(str::to_ascii_lowercase).collect();
    if !crate::grammar::color_scheme(&words.iter().map(String::as_str).collect::<Vec<_>>()) {
        return None;
    }
    let has = |word: &str| words.iter().any(|w| w == word);
    let night = prefs.color_scheme == starfish_css::ColorScheme::Dark;
    Some(if has("normal") { normal } else { has("dark") && (night || !has("light")) })
}

/// Whether a word in the value of `name` may be a colour, not a name of the page's own.
fn takes_color(name: &str) -> bool {
    let all = [
        "background", "border", "outline", "box-shadow", "text-shadow", "column-rule", "row-rule", "rule",
        "text-decoration", "text-emphasis", "list-style-image", "mask", "filter", "fill", "stroke",
    ];
    name.contains("color") || all.iter().any(|p| name.starts_with(p))
}

/// `comps` in a dark scheme with each system colour replaced by its colour there.
fn dark_colors(comps: Vec<Component>) -> Vec<Component> {
    let dark = |word: &str| starfish_css::dark_system_color(&word.to_ascii_lowercase());
    let mut out = Vec::with_capacity(comps.len());
    for c in comps {
        match &c {
            Component::Keyword(k) => out.push(dark(k).map_or(c.clone(), Component::Color)),
            Component::Function { name, raw_args } if name != "url" => {
                let word = |c: char| c.is_ascii_alphanumeric() || "-_".contains(c);
                // Each run of letters is a word, each other character is one of its own.
                let mut text = String::new();
                let mut rest = raw_args.as_str();
                while let Some(first) = rest.chars().next() {
                    let end = match word(first) {
                        true => rest.find(|c| !word(c)).unwrap_or(rest.len()),
                        false => first.len_utf8(),
                    };
                    let (one, after) = rest.split_at(end);
                    match dark(one) {
                        Some(color) => text.push_str(&starfish_css::serialize_rgba(color)),
                        None => text.push_str(one),
                    }
                    rest = after;
                }
                match text == *raw_args {
                    true => out.push(c.clone()),
                    false => {
                        let text = format!("{name}({text})");
                        out.extend(starfish_css::parse_component_values(&text));
                    }
                }
            }
            _ => out.push(c),
        }
    }
    out
}

/// E149-M5: `comps` with each `light-dark()`, also inside a function, replaced by the
/// one of its colours that is for the scheme, and in a dark one the system colours;
/// `None`: there is none.
fn resolve_scheme(comps: &[Component], dark: bool, name: &str) -> Option<Vec<Component>> {
    const NAME: &str = "light-dark(";
    let find = |s: &str| s.as_bytes().windows(NAME.len()).position(|w| w.eq_ignore_ascii_case(NAME.as_bytes()));
    let uses = |c: &Component| match c {
        Component::Function { name, raw_args } => {
            name == "light-dark" || name != "url" && find(raw_args).is_some()
        }
        _ => false,
    };
    if !comps.iter().any(uses) {
        return (dark && takes_color(name)).then(|| dark_colors(comps.to_vec()));
    }
    let mut out = Vec::with_capacity(comps.len());
    for c in comps {
        let Component::Function { name, raw_args } = c else {
            out.push(c.clone());
            continue;
        };
        if !uses(c) {
            out.push(c.clone());
            continue;
        }
        let mut text = format!("{name}({raw_args})");
        while let Some(i) = find(&text) {
            let mut depth = 0;
            let end = text[i..].find(|c| {
                depth += i32::from(c == '(') - i32::from(c == ')');
                c == ')' && depth == 0
            })?;
            let of = split_top_level_commas(&text[i + NAME.len()..i + end]);
            let [light, night] = &of[..] else { return None };
            let color = if dark { night } else { light }.trim().to_string();
            text.replace_range(i..=i + end, &color);
        }
        out.extend(starfish_css::parse_component_values(&text));
    }
    Some(if dark && takes_color(name) { dark_colors(out) } else { out })
}

fn current_color_at(s: &str) -> Option<usize> {
    const NAME: &[u8] = b"currentcolor";
    s.as_bytes().windows(NAME.len()).position(|w| w.eq_ignore_ascii_case(NAME))
}

pub(crate) fn uses_current_color(comps: &[Component]) -> bool {
    comps.iter().any(|c| match c {
        Component::Keyword(k) => k.eq_ignore_ascii_case("currentcolor"),
        Component::Function { name, raw_args } => {
            name != "url" && current_color_at(raw_args).is_some()
        }
        _ => false,
    })
}

/// E108-M4: `comps` with each `currentColor`, also inside a function, replaced
/// by `color` (the cascade applies `color` first); `None`: there is none.
fn resolve_current_color(comps: &[Component], color: Rgba) -> Option<Vec<Component>> {
    const NAME: &str = "currentcolor";
    let find = current_color_at;
    let uses = |c: &Component| uses_current_color(std::slice::from_ref(c));
    if !uses_current_color(comps) {
        return None;
    }
    let mut out = Vec::with_capacity(comps.len());
    for c in comps {
        match c {
            Component::Function { name, raw_args } if uses(c) => {
                let mut args = raw_args.clone();
                while let Some(i) = find(&args) {
                    args.replace_range(i..i + NAME.len(), &starfish_css::serialize_rgba(color));
                }
                out.extend(starfish_css::parse_component_values(&format!("{name}({args})")));
            }
            Component::Keyword(_) if uses(c) => out.push(Component::Color(color)),
            _ => out.push(c.clone()),
        }
    }
    Some(out)
}

/// Replace every `var(--name[, fallback])` in `comps` with the custom property's
/// value (or, failing that, its parsed fallback). Returns `None` if any var is
/// unresolved with no fallback. Non-var components are cloned through
/// unchanged. E127-M1: `stack` holds the custom properties being
/// resolved: one in a cycle, or whose own `var()` does not resolve, is
/// guaranteed-invalid, so its fallback is taken (CSS Variables §2.3, §3).
pub(crate) fn substitute_vars(
    comps: &[Component],
    custom: &crate::custom::Values,
    stack: &mut Vec<String>,
) -> Option<Vec<Component>> {
    if stack.len() > 32 {
        return None; // runaway nesting
    }
    let mut out = Vec::with_capacity(comps.len());
    for c in comps {
        match c {
            Component::Function { name, raw_args } if name == "var" => {
                // Split on the FIRST comma: `--name` (case-preserved) + fallback.
                let (var_name, fallback) = match raw_args.split_once(',') {
                    Some((n, f)) => (n.trim(), Some(f.trim())),
                    None => (raw_args.trim(), None),
                };
                // E127-M1: the name as the tokenizer reads it (`--\30` is `--0`).
                let var_name = match &starfish_css::parse_component_values(var_name)[..] {
                    [Component::Keyword(k)] => k.clone(),
                    _ => var_name.to_string(),
                };
                // In a cycle (its fallback too): the property being resolved fails.
                if stack.contains(&var_name) {
                    return None;
                }
                let resolved = custom.get(var_name.as_str()).and_then(|v| {
                    stack.push(var_name);
                    let r = substitute_vars(v, custom, stack);
                    stack.pop();
                    r
                });
                match (resolved, fallback) {
                    // E127-M1: a value that grows past a bound is invalid, as in
                    // browsers (`--v1: var(--v0) var(--v0)` 31 times over).
                    (Some(r), _) if out.len() + r.len() > 100_000 => return None,
                    (Some(r), _) => out.extend(r),
                    (None, Some(f)) => {
                        let f = starfish_css::parse_component_values(f);
                        out.extend(substitute_vars(&f, custom, stack)?);
                    }
                    (None, None) => return None, // unresolved, no fallback → invalid
                }
            }
            Component::Function { name, raw_args } if name == "env" => {
                let replacement = starfish_css::parse_component_values(env_value(raw_args)?);
                let resolved = substitute_vars(&replacement, custom, stack)?;
                out.extend(resolved);
            }
            // E127-M2: a var() in the arguments: substituted, then the
            // function parsed again.
            Component::Function { name, raw_args } if holds_var(raw_args) => {
                let text = substitute_text(raw_args, custom, stack)?;
                out.extend(starfish_css::parse_component_values(&format!("{name}({text})")));
            }
            other => out.push(other.clone()),
        }
    }
    Some(out)
}

/// E149-M3: the arguments of a function with each `var()` and `env()` replaced; the
/// rest stays as it is written, a colour that is outside of sRGB, too.
fn substitute_text(
    raw: &str,
    custom: &crate::custom::Values,
    stack: &mut Vec<String>,
) -> Option<String> {
    let (bytes, mut out, mut from, mut i) = (raw.as_bytes(), String::new(), 0, 0);
    let mut quote = None;
    while i < bytes.len() {
        let name = i > 0 && (bytes[i - 1].is_ascii_alphanumeric() || b"-_".contains(&bytes[i - 1]));
        let func = raw.get(i..i + 4).filter(|f| matches!(*f, "var(" | "env("));
        match bytes[i] {
            b'\\' => i += 1,
            b if quote.is_some() => quote = quote.filter(|q| *q != b),
            b @ (b'"' | b'\'') => quote = Some(b),
            _ if func.is_some() && !name => {
                let mut depth = 0;
                let end = raw[i..].find(|c| {
                    depth += i32::from(c == '(') - i32::from(c == ')');
                    c == ')' && depth == 0
                });
                let end = end.map_or(raw.len(), |n| i + n + 1);
                let comps = starfish_css::parse_component_values(&raw[i..end]);
                out.push_str(&raw[from..i]);
                out.push_str(&components_text(&substitute_vars(&comps, custom, stack)?));
                (from, i) = (end, end);
                continue;
            }
            _ => {}
        }
        i += 1;
    }
    out.push_str(&raw[from..]);
    // As when each value on its way was looked at.
    (out.len() <= 1_000_000).then_some(out)
}

// --- value helpers ---

fn as_length(comps: &[Component], em_basis: f32, rem: f32, vp: Viewport) -> Option<Length> {
    if comps.len() != 1 {
        return None;
    }
    // Math-function length (E13-M2 calc, E24-M1 min/max/clamp/round/mod/rem):
    // fires only on a math function; normalizes pure px/% back to Px/Percent so
    // plain lengths stay byte-identical.
    if let Component::Function { name, raw_args } = &comps[0] {
        // env(name[, fallback]) (E24-M3): no real device chrome, so an inset
        // always resolves to its fallback (or 0 when absent).
        if name.eq_ignore_ascii_case("env") {
            return resolve_env_length(raw_args, em_basis, rem, vp);
        }
        if crate::calc::is_math_fn(name) {
            return crate::calc::eval_math_fn(name, raw_args, em_basis, rem, vp);
        }
    }
    match &comps[0] {
        Component::Dimension { value, unit } => match unit.as_str() {
            "px" => Some(Length::Px(*value)),
            "%" => Some(Length::Percent(*value)),
            "em" => Some(Length::Px(*value * em_basis)),
            "rem" => Some(Length::Px(*value * rem)),
            // viewport units (E13-M3) → absolute px against the viewport.
            "vw" => Some(Length::Px(*value / 100.0 * vp.width)),
            "vh" => Some(Length::Px(*value / 100.0 * vp.height)),
            "vmin" => Some(Length::Px(*value / 100.0 * vp.width.min(vp.height))),
            "vmax" => Some(Length::Px(*value / 100.0 * vp.width.max(vp.height))),
            // E107-M5: absolute / font-relative / logical viewport units.
            u => crate::calc::extra_unit_px(u, em_basis, vp).map(|f| Length::Px(*value * f)),
        },
        Component::Number(n) if *n == 0.0 => Some(Length::Px(0.0)),
        Component::Keyword(k) if k.eq_ignore_ascii_case("auto") => Some(Length::Auto),
        _ => None,
    }
}

/// Resolve `env(name[, fallback])` to a length (E24-M3).
fn resolve_env_length(raw_args: &str, em_basis: f32, rem: f32, vp: Viewport) -> Option<Length> {
    as_length(&starfish_css::parse_component_values(env_value(raw_args)?), em_basis, rem, vp)
}

/// Return the substring after the first top-level (paren-aware) comma, or
/// `None` if there is none.
fn split_first_top_comma(s: &str) -> Option<&str> {
    let mut depth = 0i32;
    for (i, ch) in s.char_indices() {
        match ch {
            '(' => depth += 1,
            ')' => depth -= 1,
            ',' if depth == 0 => return Some(&s[i + 1..]),
            _ => {}
        }
    }
    None
}

/// Length but `auto` is coerced to `Px(0)` (padding can't be auto).
pub(crate) fn as_length_no_auto(comps: &[Component], em_basis: f32, rem: f32, vp: Viewport) -> Option<Length> {
    match as_length(comps, em_basis, rem, vp) {
        Some(Length::Auto) => Some(Length::Px(0.0)),
        other => other,
    }
}

fn set_len(comps: &[Component], em_basis: f32, rem: f32, vp: Viewport, slot: &mut Length) {
    if let Some(l) = as_length(comps, em_basis, rem, vp) {
        *slot = l;
    }
}

/// `aspect-ratio` (E18-M1): `auto`, `<ratio>` or (E119-M1) both, as (the
/// ratio, `auto` given); `<ratio>` is `<number>` (`1.5`) or `<w> / <h>`
/// (`16/9`, the slash a `Component::Raw("/")`). A ratio with a zero term is
/// degenerate: as `auto`. `None` when malformed.
fn aspect_ratio_of(comps: &[Component]) -> Option<(Option<f32>, bool)> {
    let auto = |c: &Component| matches!(c, Component::Keyword(k) if k.eq_ignore_ascii_case("auto"));
    let ratio = match comps {
        [first, rest @ ..] if auto(first) => rest,
        [rest @ .., last] if auto(last) => rest,
        all => all,
    };
    let given = ratio.len() < comps.len();
    let r = match ratio {
        [] if given => return Some((None, true)),
        [Component::Number(n)] if *n >= 0.0 => *n,
        [Component::Number(w), Component::Raw(s), Component::Number(h)]
            if s == "/" && *w >= 0.0 && *h >= 0.0 =>
        {
            *w / *h
        }
        _ => return None,
    };
    Some(((r > 0.0 && r.is_finite()).then_some(r), given))
}

/// `object-fit` keyword (E15-M1). Unknown keywords ignored (`None`).
fn object_fit_of(comps: &[Component]) -> Option<ObjectFit> {
    match comps {
        [Component::Keyword(k)] => match k.to_ascii_lowercase().as_str() {
            "fill" => Some(ObjectFit::Fill),
            "contain" => Some(ObjectFit::Contain),
            "cover" => Some(ObjectFit::Cover),
            "none" => Some(ObjectFit::None),
            "scale-down" => Some(ObjectFit::ScaleDown),
            _ => None,
        },
        // E215-M8: `[contain | cover] || scale-down` (CSS Images 4 §5.1)
        [Component::Keyword(a), Component::Keyword(b)] => {
            let (a, b) = (a.to_ascii_lowercase(), b.to_ascii_lowercase());
            match (&*a, &*b) {
                ("contain", "scale-down") | ("scale-down", "contain") => Some(ObjectFit::ScaleDown),
                ("cover", "scale-down") | ("scale-down", "cover") => Some(ObjectFit::CoverScaleDown),
                _ => None,
            }
        }
        _ => None,
    }
}

/// `image-rendering` keyword (E15-M1). `smooth`/`high-quality` → bilinear;
/// `auto`/`pixelated`/`crisp-edges` → nearest. Unknown keywords ignored.
fn image_rendering_of(comps: &[Component]) -> Option<ImageRendering> {
    match comps {
        [Component::Keyword(k)] => match k.to_ascii_lowercase().as_str() {
            "auto" => Some(ImageRendering::Auto),
            "smooth" => Some(ImageRendering::Smooth),
            "high-quality" => Some(ImageRendering::HighQuality),
            "pixelated" => Some(ImageRendering::Pixelated),
            "crisp-edges" => Some(ImageRendering::CrispEdges),
            _ => None,
        },
        _ => None,
    }
}

/// `box-sizing` keyword (E13-M1). Unknown keywords are ignored (`None`).
/// `vertical-align` (E89-M1): a keyword, or a length / percentage.
fn vertical_align_of(
    comps: &[Component],
    em_basis: f32,
    rem: f32,
    vp: Viewport,
) -> Option<VerticalAlign> {
    if let [Component::Keyword(k)] = comps {
        return match k.to_ascii_lowercase().as_str() {
            "baseline" => Some(VerticalAlign::Baseline),
            "sub" => Some(VerticalAlign::Sub),
            "super" => Some(VerticalAlign::Super),
            "text-top" => Some(VerticalAlign::TextTop),
            "text-bottom" => Some(VerticalAlign::TextBottom),
            "middle" => Some(VerticalAlign::Middle),
            "top" => Some(VerticalAlign::Top),
            "bottom" => Some(VerticalAlign::Bottom),
            _ => None,
        };
    }
    as_length(comps, em_basis, rem, vp)
        .filter(|l| *l != Length::Auto)
        .map(VerticalAlign::Length)
}

fn box_sizing_of(comps: &[Component]) -> Option<BoxSizing> {
    match comps {
        [Component::Keyword(k)] => match k.to_ascii_lowercase().as_str() {
            "content-box" => Some(BoxSizing::ContentBox),
            "border-box" => Some(BoxSizing::BorderBox),
            _ => None,
        },
        _ => None,
    }
}

/// `max-width`/`max-height` value (E13-M1). The `none` keyword maps to the
/// `Length::Auto` "no maximum" sentinel; an explicit `auto` is invalid on max-*
/// and is ignored (leaving the initial Auto). Other values store the parsed
/// length, but a parsed `Auto` is never stored (it would be the wrong sentinel).
fn set_max_len(comps: &[Component], em_basis: f32, rem: f32, vp: Viewport, slot: &mut Length) {
    if let [Component::Keyword(k)] = comps {
        if k.eq_ignore_ascii_case("none") {
            *slot = Length::Auto;
            return;
        }
        if k.eq_ignore_ascii_case("auto") {
            return; // invalid on max-* → ignore
        }
    }
    match as_sizing(comps, em_basis, rem, vp) {
        Some(Length::Auto) | None => {}
        Some(l) => *slot = l,
    }
}

/// E108-M4: a length or a content sizing keyword.
fn as_sizing(comps: &[Component], em_basis: f32, rem: f32, vp: Viewport) -> Option<Length> {
    // E135-M1: a negative size is invalid (a math function's result is not).
    if matches!(comps, [Component::Dimension { value, .. }] if *value < 0.0) {
        return None;
    }
    let [Component::Keyword(k)] = comps else {
        return as_length(comps, em_basis, rem, vp);
    };
    let k = k.to_ascii_lowercase();
    let size = match k.trim_start_matches("-webkit-").trim_start_matches("-moz-") {
        "min-content" => ContentSize::Min,
        "max-content" => ContentSize::Max,
        "fit-content" => ContentSize::Fit,
        "stretch" | "fill-available" | "available" => ContentSize::Stretch, // E221-M2
        _ => return as_length(comps, em_basis, rem, vp),
    };
    Some(Length::Content(size))
}

/// E108-M4: a `flex-basis`.
fn as_basis(comps: &[Component], em_basis: f32, rem: f32, vp: Viewport) -> Option<Length> {
    match comps {
        [Component::Keyword(k)] if k.eq_ignore_ascii_case("content") => {
            Some(Length::Content(ContentSize::Max))
        }
        _ => as_sizing(comps, em_basis, rem, vp).map(|l| in_range(l, comps)),
    }
}

fn set_sizing(comps: &[Component], em_basis: f32, rem: f32, vp: Viewport, slot: &mut Length) {
    if let Some(l) = as_sizing(comps, em_basis, rem, vp) {
        *slot = l;
    }
}

/// px-only resolvable forms (border widths / font-size). `em` uses `em_basis`.
fn as_px_with(comps: &[Component], em_basis: f32, rem: f32, vp: Viewport) -> Option<f32> {
    if comps.len() != 1 {
        return None;
    }
    // Math functions in a px-only context (E13-M2/E24-M1): a percent part is
    // invalid here, so only a pure-px result (`Length::Px`) is accepted.
    if let Component::Function { name, raw_args } = &comps[0] {
        if crate::calc::is_math_fn(name) {
            return match crate::calc::eval_math_fn(name, raw_args, em_basis, rem, vp)? {
                Length::Px(v) => Some(v),
                _ => None,
            };
        }
    }
    match &comps[0] {
        Component::Dimension { value, unit } => match unit.as_str() {
            "px" => Some(*value),
            "em" => Some(*value * em_basis),
            "rem" => Some(*value * rem),
            // viewport units (E13-M3).
            "vw" => Some(*value / 100.0 * vp.width),
            "vh" => Some(*value / 100.0 * vp.height),
            "vmin" => Some(*value / 100.0 * vp.width.min(vp.height)),
            "vmax" => Some(*value / 100.0 * vp.width.max(vp.height)),
            u => crate::calc::extra_unit_px(u, em_basis, vp).map(|f| *value * f), // E107-M5
        },
        Component::Number(n) => Some(*n),
        _ => None,
    }
}

fn single_percent(comps: &[Component]) -> Option<f32> {
    match comps {
        [Component::Dimension { value, unit }] if unit == "%" => Some(*value),
        _ => None,
    }
}

/// E209-M6: a line with a negative width, which is invalid (a math function's result is not).
pub(crate) fn negative_line(decl: &Declaration) -> bool {
    let name = decl.name.as_str();
    let line = name.starts_with("border") && !["radius", "spacing", "image"].iter().any(|n| name.contains(n))
        || matches!(name, "outline" | "outline-width");
    line && decl.value.components.iter().any(|c| matches!(c, Component::Dimension { value, .. } if *value < 0.0))
}

fn border_width_keyword(comps: &[Component]) -> Option<f32> {
    match comps {
        [Component::Keyword(k)] => match k.to_ascii_lowercase().as_str() {
            "thin" => Some(1.0),
            "medium" => Some(3.0),
            "thick" => Some(5.0),
            _ => None,
        },
        _ => None,
    }
}

fn as_color(comps: &[Component]) -> Option<Rgba> {
    match comps {
        [Component::Color(c)] => Some(*c),
        [Component::Keyword(k)] if k.eq_ignore_ascii_case("transparent") => Some(TRANSPARENT),
        [Component::Keyword(k)] => starfish_css::parse_color(k), // E116-M3: `Canvas`
        _ => None,
    }
}

/// First color in a list (for the `background` shorthand).
fn first_color(comps: &[Component]) -> Option<Rgba> {
    for c in comps {
        match c {
            Component::Color(rgba) => return Some(*rgba),
            Component::Keyword(k) if k.eq_ignore_ascii_case("transparent") => {
                return Some(TRANSPARENT)
            }
            // E116-M3: a system colour (`Canvas`), which the parser keeps a
            // keyword (`mark` may name an animation).
            Component::Keyword(k) => {
                if let Some(c) = starfish_css::parse_color(k) {
                    return Some(c);
                }
            }
            _ => {}
        }
    }
    None
}

// --- E2-M5: background / linear-gradient / border-radius / box-shadow ---
// --- E16-M2: background layers (image/size/position/repeat) ---

/// Strip a single pair of matching `"`/`'` quotes from a `url(...)` raw arg.
pub(crate) fn strip_quotes(raw: &str) -> String {
    let t = raw.trim();
    let b = t.as_bytes();
    if b.len() >= 2 && (b[0] == b'"' || b[0] == b'\'') && b[b.len() - 1] == b[0] {
        t[1..t.len() - 1].to_string()
    } else {
        t.to_string()
    }
}

/// Split `comps` into top-level comma-separated groups (one per background
/// layer). A `linear-gradient(...)` keeps its inner commas (it's one
/// `Component::Function`), so only `Component::Comma` separators split layers.
pub(crate) fn split_layers(comps: &[Component]) -> Vec<&[Component]> {
    let mut out = Vec::new();
    let mut start = 0;
    for (i, c) in comps.iter().enumerate() {
        if matches!(c, Component::Comma) {
            out.push(&comps[start..i]);
            start = i + 1;
        }
    }
    out.push(&comps[start..]);
    out
}

/// E48-M2: resolve a single background-image `Function` to a `BgImage`.
/// Handles `url(...)`, the gradient flavours (with `repeating-` prefix), and
/// `image-set(...)` / `-webkit-image-set(...)`. Returns `None` for anything
/// else (e.g. `none`, an unparseable gradient).
fn bg_image_from_function(name: &str, raw_args: &str, u: grid::Units) -> Option<BgImage> {
    if name.eq_ignore_ascii_case("url") {
        return Some(BgImage::Url(strip_quotes(raw_args)));
    }
    // E48-M2: `image-set()` picks the dpr=1 candidate, then recurses on its
    // image. `-webkit-image-set()` is an accepted alias.
    if name.eq_ignore_ascii_case("image-set") || name.eq_ignore_ascii_case("-webkit-image-set") {
        return image_set_pick(raw_args, u);
    }
    // E48-M3: `cross-fade()` / `-webkit-cross-fade()` blends two image operands.
    if name.eq_ignore_ascii_case("cross-fade") || name.eq_ignore_ascii_case("-webkit-cross-fade") {
        let webkit = name.eq_ignore_ascii_case("-webkit-cross-fade");
        return cross_fade_parse(raw_args, webkit, u);
    }
    // E215-M5: `image(<color>)` (CSS Images 4 §2.4).
    if name.eq_ignore_ascii_case("image") {
        return match parse_component_values(raw_args)[..] {
            [ref c] => crate::gradient::color(c).map(solid),
            _ => None,
        };
    }
    // E48-M1: `repeating-` prefix selects the repeating flavour.
    let (gname, rep) = strip_repeating(name);
    if gname.eq_ignore_ascii_case("linear-gradient") {
        return crate::gradient::linear(raw_args, rep, u).map(BgImage::Gradient);
    }
    if gname.eq_ignore_ascii_case("radial-gradient") {
        return crate::gradient::radial(raw_args, rep, u).map(BgImage::Radial);
    }
    if gname.eq_ignore_ascii_case("conic-gradient") {
        return crate::gradient::conic(raw_args, rep, u).map(BgImage::Conic);
    }
    None
}

/// E215-M5: `color` as an image: a gradient of nothing else.
fn solid(color: Rgba) -> BgImage {
    let stop = crate::GradientStop { color, wide: None, pos: None, hint: None };
    BgImage::Gradient(crate::LinearGradient {
        angle_deg: 180.0,
        corner: None,
        stops: vec![stop; 2],
        repeating: false,
        mix: starfish_css::ColorMix::SRGB,
    })
}

/// E215-M6: a `<resolution>` in `dppx`.
pub(crate) fn resolution(c: &Component) -> Option<f32> {
    let dppx = |v: f32, unit: &str| match unit.to_ascii_lowercase().as_str() {
        "x" | "dppx" => Some(v),
        "dpi" => Some(v / 96.0),
        "dpcm" => Some(v * 2.54 / 96.0),
        _ => None,
    };
    match c {
        Component::Dimension { value, unit } => dppx(*value, unit),
        Component::Function { name, raw_args } if crate::calc::is_math_fn(name) => {
            let math = starfish_css::serialize_specified_math(&format!("{name}({raw_args})"))?;
            // shortcut: `1x` for one with `sign()` or the like; evaluate that when a page has one.
            let sum = math.strip_prefix("calc(").and_then(|m| m.strip_suffix("dppx)")?.parse().ok());
            Some(sum.unwrap_or(1.0f32).max(0.0))
        }
        _ => None,
    }
}

/// E215-M6: whether images of this MIME type can be drawn.
fn draws(kind: &str) -> bool {
    let kind = kind.trim().to_ascii_lowercase();
    let known = ["png", "jpeg", "jpg", "gif", "webp", "bmp", "svg+xml"];
    kind.strip_prefix("image/").is_some_and(|k| known.contains(&k))
}

/// E48-M2: from `image-set()` raw args `[<image> | <string>] [<resolution> || type(<string>)]?, …`
/// the image for a screen of `1x`: the one of the smallest resolution from there on, else of
/// the largest one (`1x` if it has none). E215-M6: of the types that can be drawn, and not
/// of no resolution; nothing is drawn if there is no such image.
fn image_set_pick(raw_args: &str, u: grid::Units) -> Option<BgImage> {
    let comps = parse_component_values(raw_args);
    let mut best: Option<(f32, BgImage)> = None;
    for option in split_layers(&comps) {
        let (image, rest) = option.split_first()?;
        let image = match image {
            Component::Str(url) => BgImage::Url(url.to_string()),
            Component::Function { name, raw_args } => bg_image_from_function(name, raw_args, u)?,
            _ => return None,
        };
        let (mut at, mut drawn) = (1.0, true);
        for c in rest {
            match c {
                Component::Function { name, raw_args } if name.eq_ignore_ascii_case("type") => {
                    drawn = draws(&strip_quotes(raw_args));
                }
                // E149-M4: one below zero is invalid, and the declaration with it.
                c => at = resolution(c).filter(|r| *r >= 0.0)?,
            }
        }
        // Whether `a` is a better resolution than `b`.
        let better = |a: f32, b: f32| if a >= 1.0 { b < 1.0 || a < b } else { b < 1.0 && a > b };
        if drawn && at > 0.0 && best.as_ref().is_none_or(|(b, _)| better(at, *b)) {
            best = Some((at, image));
        }
    }
    Some(match best {
        Some((at, BgImage::Url(url))) if at != 1.0 => BgImage::Url(format!("{url}{}{at}", crate::DENSITY)),
        Some((_, image)) => image,
        None => BgImage::Url(String::new()),
    })
}

/// E215-M6: the file a lone `url()` or an `image-set()` stands for, where only a file will do.
// shortcut: no gradient or `cross-fade()` as a `list-style-image` or in `content`; give those
// boxes a `BgImage` when a page has one.
fn image_url(c: &Component) -> Option<String> {
    let Component::Function { name, raw_args } = c else { return None };
    let set = ["url", "image-set", "-webkit-image-set"].iter().any(|n| name.eq_ignore_ascii_case(n));
    let u = grid::Units { em: 16.0, rem: 16.0, vp: Viewport::default() };
    match set.then(|| bg_image_from_function(name, raw_args, u))?? {
        BgImage::Url(url) => Some(url),
        _ => None,
    }
}

/// E48-M3: `cross-fade([<percentage>? && [<image> | <color>]]#)` (CSS Images 4 §2.6), and
/// `-webkit-cross-fade(<image>, <image>, <p>)` for the second one at `<p>` over the first.
fn cross_fade_parse(raw_args: &str, webkit: bool, u: grid::Units) -> Option<BgImage> {
    let comps = parse_component_values(raw_args);
    let mut parts = split_layers(&comps);
    let mut by = None;
    if webkit {
        by = Some(match parts[..] {
            [_, _, [p]] => percent_of(p, u)?,
            _ => return None,
        });
        parts.truncate(2);
    }
    let mut images = Vec::new();
    for part in parts {
        let (mut image, mut weight) = (None, None);
        for c in part {
            match (c, percent_of(c, u)) {
                (_, Some(p)) if weight.is_none() => weight = Some(p),
                (c, _) if image.is_none() && crate::gradient::color(c).is_some() => image = crate::gradient::color(c).map(solid),
                (Component::Function { name, raw_args }, None) if image.is_none() => {
                    image = Some(bg_image_from_function(name, raw_args, u)?);
                }
                _ => return None,
            }
        }
        images.push((image?, weight));
    }
    if let (Some(p), [a, b]) = (by, &mut images[..]) {
        (a.1, b.1) = (Some(1.0 - p), Some(p));
    }
    // Those without a weight share what the others leave; more than 100% is scaled down.
    let given: f32 = images.iter().filter_map(|(_, w)| *w).sum();
    let without = images.iter().filter(|(_, w)| w.is_none()).count();
    let rest = (1.0 - given).max(0.0) / without.max(1) as f32;
    let scale = given.max(1.0);
    Some(BgImage::CrossFade(images.into_iter().map(|(i, w)| (i, w.unwrap_or(rest) / scale)).collect()))
}

/// E48-M3: a percentage or a number (`-webkit-cross-fade()`) as a part of 1.
fn percent_of(c: &Component, u: grid::Units) -> Option<f32> {
    let p = match c {
        Component::Number(n) => *n,
        c => match comp_length_pct(c, u.em, u.rem, u.vp)? {
            LengthPct::Percent(p) => p / 100.0,
            _ => return None,
        },
    };
    Some(p.clamp(0.0, 1.0))
}

/// E108-M7: keep the list one of the `background-*` longhands declares (not an
/// empty one: nothing usable was parsed) and give it to the layers.
fn set_background_list<T>(
    style: &mut ComputedStyle,
    list: fn(&mut BackgroundLists) -> &mut Vec<T>,
    vals: Vec<T>,
) {
    if !vals.is_empty() {
        *list(style.background_lists.get_or_insert_default()) = vals;
        lay_background(style);
    }
}

/// The declared lists onto the layers, each repeated as needed.
fn lay_background(style: &mut ComputedStyle) {
    let Some(lists) = &style.background_lists else { return };
    for (i, l) in style.background_layers.iter_mut().enumerate() {
        lay(lists, i, l);
    }
}

/// E139-M3: a layer for each value of the lists declared, without an image.
pub(crate) fn bare_background_layers(style: &ComputedStyle) -> Vec<BackgroundLayer> {
    let Some(l) = &style.background_lists else { return Vec::new() };
    let boxes = l.origin.len().max(l.clip.len()).max(l.attachment.len());
    let n = [l.size.len(), l.position.len(), l.repeat.len(), boxes];
    let layer = |i| {
        let mut layer = BackgroundLayer::new(BgImage::Url(String::new()));
        lay(l, i, &mut layer);
        layer
    };
    (0..n.into_iter().max().unwrap_or(0)).map(layer).collect()
}

/// The values of `lists` for layer `i`.
fn lay(lists: &BackgroundLists, i: usize, l: &mut BackgroundLayer) {
    nth(&lists.size, i, &mut l.size);
    nth(&lists.position, i, &mut l.position);
    nth(&lists.repeat, i, &mut l.repeat);
    nth(&lists.origin, i, &mut l.origin);
    nth(&lists.clip, i, &mut l.clip);
    nth(&lists.attachment, i, &mut l.attachment);
}

fn nth<T: Copy>(list: &[T], i: usize, to: &mut T) {
    if !list.is_empty() {
        *to = list[i % list.len()];
    }
}

/// E108-M9: `set_background_list` of a `mask-*` longhand.
fn set_mask_list<T>(style: &mut ComputedStyle, list: fn(&mut MaskLists) -> &mut Vec<T>, vals: Vec<T>) {
    if !vals.is_empty() {
        *list(style.mask_lists.get_or_insert_default()) = vals;
        lay_mask(style);
    }
}

fn lay_mask(style: &mut ComputedStyle) {
    let Some(lists) = &style.mask_lists else { return };
    for (i, m) in style.mask.iter_mut().enumerate() {
        *m = MaskSpec::new(m.layer.image.clone()); // E200-M2: a list may be gone
        lay(&lists.layer, i, &mut m.layer);
        nth(&lists.mode, i, &mut m.mode);
        nth(&lists.composite, i, &mut m.composite);
    }
}

/// The mode and composite (also in the words of `-webkit-mask-composite`) of a
/// comma group.
fn mask_keywords(g: &[Component]) -> (MaskMode, MaskComposite) {
    let mut out = (MaskMode::Alpha, MaskComposite::Add);
    for c in g {
        let Component::Keyword(k) = c else { continue };
        match k.to_ascii_lowercase().as_str() {
            "luminance" => out.0 = MaskMode::Luminance,
            "subtract" | "source-out" => out.1 = MaskComposite::Subtract,
            "intersect" | "source-in" => out.1 = MaskComposite::Intersect,
            "exclude" | "xor" => out.1 = MaskComposite::Exclude,
            _ => {}
        }
    }
    out
}

/// `background-image` → one layer per comma group. A group yields a layer only
/// if it holds a `url(...)` or `linear-gradient(...)`; `none`/unknown groups are
/// skipped. Each layer defaults to size=Auto, position=(0%,0%), repeat=Repeat.
fn parse_bg_image_list(comps: &[Component], u: grid::Units) -> Vec<BackgroundLayer> {
    let mut layers = Vec::new();
    for group in split_layers(comps) {
        let mut image = None;
        for c in group {
            if let Component::Function { name, raw_args } = c {
                if let Some(img) = bg_image_from_function(name, raw_args, u) {
                    image = Some(img);
                    break;
                }
            }
        }
        layers.extend(image.map(BackgroundLayer::new));
    }
    layers
}

/// The first image of a comma group; `none` or an unusable one → `None`.
fn parse_one_mask_image(group: &[Component], u: grid::Units) -> Option<BgImage> {
    group.iter().find_map(|c| match c {
        Component::Function { name, raw_args } => bg_image_from_function(name, raw_args, u),
        _ => None,
    })
}

/// One axis token of `background-size`: `auto` / `<percent>` / `<length>`.
fn parse_bg_size_axis(c: &Component, em: f32, rem: f32, vp: Viewport) -> Option<BgSizeAxis> {
    match c {
        Component::Keyword(k) if k.eq_ignore_ascii_case("auto") => Some(BgSizeAxis::Auto),
        _ => comp_length_pct(c, em, rem, vp).map(BgSizeAxis::Length),
    }
}

/// `background-size` per comma group → one `BgSize`. `cover`/`contain` keywords,
/// else 1-2 axis tokens (`Explicit`; a missing 2nd axis = `Auto`); no usable
/// token → `Auto`.
fn parse_bg_size_list(comps: &[Component], em: f32, rem: f32, vp: Viewport) -> Vec<BgSize> {
    let mut out = Vec::new();
    for group in split_layers(comps) {
        if let [Component::Keyword(k)] = group {
            if k.eq_ignore_ascii_case("cover") {
                out.push(BgSize::Cover);
                continue;
            }
            if k.eq_ignore_ascii_case("contain") {
                out.push(BgSize::Contain);
                continue;
            }
        }
        let mut axes = Vec::new();
        for c in group {
            if let Some(a) = parse_bg_size_axis(c, em, rem, vp) {
                axes.push(a);
                if axes.len() == 2 {
                    break;
                }
            }
        }
        match axes.as_slice() {
            [x] => out.push(BgSize::Explicit(*x, BgSizeAxis::Auto)),
            [x, y] => out.push(BgSize::Explicit(*x, *y)),
            _ => out.push(BgSize::Auto),
        }
    }
    out
}

/// `background-position` per comma group → an `(x, y)` length-pct (reusing the
/// transform-origin parser, which understands keyword + length/percent axes).
fn parse_bg_position_list(
    comps: &[Component],
    em: f32,
    rem: f32,
    vp: Viewport,
) -> Vec<(LengthPct, LengthPct)> {
    split_layers(comps)
        .into_iter()
        .filter_map(|g| parse_position(g, em, rem, vp))
        .collect()
}

/// `background-repeat` per comma group → one `BgRepeat`.
fn parse_bg_repeat_list(comps: &[Component]) -> Vec<BgRepeat> {
    let mut out = Vec::new();
    for group in split_layers(comps) {
        // E93-M5: one or two keywords (`space round`, `no-repeat repeat`).
        let kws: Option<Vec<String>> = group
            .iter()
            .map(|c| match c {
                Component::Keyword(k) => Some(k.to_ascii_lowercase()),
                _ => None,
            })
            .collect();
        out.push(
            kws.and_then(|k| bg_repeat_of(&k))
                .unwrap_or(BgRepeat::Repeat),
        );
    }
    out
}

/// E93-M5: a one- or two-keyword `background-repeat` value (lowercase).
// shortcut: `space` / `round` paired with another keyword (`space no-repeat`)
// repeat on that axis; model per-axis space / round if a page needs it.
fn bg_repeat_of(kws: &[String]) -> Option<BgRepeat> {
    let kws: Vec<&str> = kws.iter().map(String::as_str).collect();
    let no = |k: &str| match k {
        "no-repeat" => Some(true),
        "repeat" | "space" | "round" => Some(false),
        _ => None,
    };
    Some(match kws.as_slice() {
        ["repeat-x"] => BgRepeat::RepeatX,
        ["repeat-y"] => BgRepeat::RepeatY,
        ["space"] | ["space", "space"] => BgRepeat::Space,
        ["round"] | ["round", "round"] => BgRepeat::Round,
        [k] => match no(k)? {
            true => BgRepeat::NoRepeat,
            false => BgRepeat::Repeat,
        },
        [x, y] => match (no(x)?, no(y)?) {
            (false, false) => BgRepeat::Repeat,
            (true, true) => BgRepeat::NoRepeat,
            (false, true) => BgRepeat::RepeatX,
            (true, false) => BgRepeat::RepeatY,
        },
        _ => return None,
    })
}

/// `background-origin`/`background-clip` per comma group → one `BgGeometryBox`
/// each (E47-M1). Unknown / multi-token group → `BorderBox` (the byte-identical
/// default; `background-clip` initial). `no-clip` is for masks only.
fn parse_bg_box_list(comps: &[Component]) -> Vec<BgGeometryBox> {
    let mut out = Vec::new();
    for group in split_layers(comps) {
        let b = if let [Component::Keyword(k)] = group {
            match k.to_ascii_lowercase().as_str() {
                "padding-box" => BgGeometryBox::PaddingBox,
                "content-box" | "fill-box" => BgGeometryBox::ContentBox,
                "text" => BgGeometryBox::Text, // E47-M2 (background-clip:text)
                "no-clip" => BgGeometryBox::NoClip,
                _ => BgGeometryBox::BorderBox,
            }
        } else {
            BgGeometryBox::BorderBox
        };
        out.push(b);
    }
    out
}

/// `background-attachment` per comma group → one `BgAttachment` each (E47-M2).
/// Unknown group → `Scroll` (initial). `local`/`scroll` are equivalent in the
/// one-shot renderer; `fixed` positions against the viewport origin.
fn parse_bg_attachment_list(comps: &[Component]) -> Vec<BgAttachment> {
    let mut out = Vec::new();
    for group in split_layers(comps) {
        let a = if let [Component::Keyword(k)] = group {
            match k.to_ascii_lowercase().as_str() {
                "local" => BgAttachment::Local,
                "fixed" => BgAttachment::Fixed,
                _ => BgAttachment::Scroll,
            }
        } else {
            BgAttachment::Scroll
        };
        out.push(a);
    }
    out
}

/// `background` shorthand (MVP): the first color → `background_color`; any
/// `url(...)`/`linear-gradient(...)` groups → `background_layers`. This keeps the
/// common forms byte-identical with the old single-`Background` model:
/// `background:red` → color=red, no layers; `background:linear-gradient(...)` →
/// transparent color + one gradient layer. E92-M7: each image layer also takes
/// the position `/` size, repeat, attachment and box keywords of its comma group;
/// the shorthand resets layers each time.
fn apply_background_shorthand(
    style: &mut ComputedStyle,
    comps: &[Component],
    em: f32,
    rem: f32,
    vp: Viewport,
) {
    // E121-M3: a string or a word the shorthand doesn't take makes it
    // invalid (`background: "red"`).
    // shortcut: words only; an out-of-place length or function still passes.
    let word = |k: &str| {
        let k = k.to_ascii_lowercase();
        let words = [
            "none", "repeat", "repeat-x", "repeat-y", "no-repeat", "space", "round", "scroll", "fixed",
            "local", "border-box", "padding-box", "content-box", "text", "left", "right", "top",
            "bottom", "center", "auto", "cover", "contain", "currentcolor", "transparent",
        ];
        words.contains(&k.as_str()) || starfish_css::parse_color(&k).is_some()
    };
    if comps.iter().any(|c| match c {
        Component::Str(_) => true,
        Component::Keyword(k) => !word(k),
        Component::Raw(r) => r != "/",
        _ => false,
    }) {
        return;
    }
    let u = grid::Units { em, rem, vp };
    style.background_color = first_color(comps).unwrap_or(TRANSPARENT);
    style.background_layers = parse_bg_image_list(comps, u);
    // E108-M7: what the layer of each group has; without any image the lists
    // are for those of a later `background-image`.
    let initial = || BackgroundLayer::new(BgImage::Url(String::new()));
    let mut lists = BackgroundLists::default();
    for g in split_layers(comps) {
        let has_image = g.iter().any(|c| {
            matches!(c, Component::Function { name, raw_args }
                if bg_image_from_function(name, raw_args, u).is_some())
        });
        if has_image || style.background_layers.is_empty() {
            let mut l = initial();
            apply_bg_shorthand_layer(&mut l, g, em, rem, vp);
            lists.push(&l);
        }
    }
    let mut unset = BackgroundLists::default();
    unset.push(&initial());
    style.background_lists = (lists != unset).then(|| Box::new(lists));
    lay_background(style);
}

/// E92-M7: one `background` comma group's `<position> [/ <size>]`, repeat,
/// attachment and `<box>` (first → origin and clip, second → clip) onto `l`.
fn apply_bg_shorthand_layer(
    l: &mut BackgroundLayer,
    g: &[Component],
    em: f32,
    rem: f32,
    vp: Viewport,
) {
    let slash = g
        .iter()
        .position(|c| matches!(c, Component::Raw(t) if t == "/"));
    let before = &g[..slash.unwrap_or(g.len())];
    // `parse_position` only picks position tokens (keywords, lengths), so the
    // image, colour and other keywords around them are skipped.
    if let Some(p) = parse_position(before, em, rem, vp) {
        l.position = p;
    }
    if let Some(i) = slash {
        let after = &g[i + 1..];
        match after.first() {
            Some(Component::Keyword(k)) if k.eq_ignore_ascii_case("cover") => {
                l.size = BgSize::Cover
            }
            Some(Component::Keyword(k)) if k.eq_ignore_ascii_case("contain") => {
                l.size = BgSize::Contain
            }
            _ => {
                let axes: Vec<BgSizeAxis> = after
                    .iter()
                    .map_while(|c| parse_bg_size_axis(c, em, rem, vp))
                    .take(2)
                    .collect();
                match axes.as_slice() {
                    [x] => l.size = BgSize::Explicit(*x, BgSizeAxis::Auto),
                    [x, y] => l.size = BgSize::Explicit(*x, *y),
                    _ => {}
                }
            }
        }
    }
    let mut repeats = Vec::new();
    let mut boxes = Vec::new();
    for c in g {
        let Component::Keyword(k) = c else { continue };
        match k.to_ascii_lowercase().as_str() {
            r @ ("repeat" | "no-repeat" | "repeat-x" | "repeat-y" | "space" | "round") => {
                repeats.push(r.to_string())
            }
            "fixed" => l.attachment = BgAttachment::Fixed,
            "local" => l.attachment = BgAttachment::Local,
            "padding-box" => boxes.push(BgGeometryBox::PaddingBox),
            "content-box" | "fill-box" => boxes.push(BgGeometryBox::ContentBox),
            "border-box" | "stroke-box" | "view-box" => boxes.push(BgGeometryBox::BorderBox),
            "no-clip" => l.clip = BgGeometryBox::NoClip,
            _ => {}
        }
    }
    // E93-M5: the same one / two keywords as `background-repeat`.
    if let Some(r) = bg_repeat_of(&repeats) {
        l.repeat = r;
    }
    if let Some(&o) = boxes.first() {
        l.origin = o;
        l.clip = o;
    }
    if let Some(&c) = boxes.get(1) {
        l.clip = c;
    }
}

/// E48-M1: strip a leading `repeating-` from a gradient function name. Returns
/// the bare name (e.g. `linear-gradient`) and whether the prefix was present.
fn strip_repeating(name: &str) -> (&str, bool) {
    if name.len() >= 10 && name[..10].eq_ignore_ascii_case("repeating-") {
        (&name[10..], true)
    } else {
        (name, false)
    }
}

/// Split a string on commas that are not nested inside parentheses (so an
/// `rgba(…)` stays whole). Each segment is trimmed; empty segments are dropped.
fn split_top_level_commas(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut depth = 0i32;
    let mut cur = String::new();
    for ch in s.chars() {
        match ch {
            '(' => {
                depth += 1;
                cur.push(ch);
            }
            ')' => {
                depth = (depth - 1).max(0);
                cur.push(ch);
            }
            ',' if depth == 0 => {
                let t = cur.trim();
                if !t.is_empty() {
                    out.push(t.to_string());
                }
                cur.clear();
            }
            _ => cur.push(ch),
        }
    }
    let t = cur.trim();
    if !t.is_empty() {
        out.push(t.to_string());
    }
    out
}

// --- transforms (E5-M3) ---

/// `none` → empty list; else parse each `Function` left-to-right. `None` (leave
/// unchanged) for anything else.
fn parse_transform(
    comps: &[Component],
    em: f32,
    rem: f32,
    vp: Viewport,
) -> Option<Vec<TransformFn>> {
    if let [Component::Keyword(k)] = comps {
        if k.eq_ignore_ascii_case("none") {
            return Some(Vec::new());
        }
    }
    let mut out = Vec::new();
    for c in comps {
        // E148-M1: one that is not known makes the declaration invalid.
        let Component::Function { name, raw_args } = c else { return None };
        match parse_transform_fn(name, raw_args, em, rem, vp) {
            Some(f) => out.push(f),
            // A length this cannot compute (`max(50%, 1em)`) leaves out just that.
            None if raw_args.contains('(') => {}
            None => return None,
        }
    }
    if out.is_empty() {
        None
    } else {
        Some(out)
    }
}

/// One `name(raw_args)` → a `TransformFn`. Args split on top-level commas.
fn parse_transform_fn(
    name: &str,
    raw: &str,
    em: f32,
    rem: f32,
    vp: Viewport,
) -> Option<TransformFn> {
    let args = split_top_level_commas(raw);
    match name.to_ascii_lowercase().as_str() {
        "translate" => {
            let x = parse_length_pct(args.first()?, em, rem, vp)?;
            let y = match args.get(1) {
                Some(s) => parse_length_pct(s, em, rem, vp)?,
                None => LengthPct::Px(0.0),
            };
            Some(TransformFn::Translate(x, y))
        }
        "translatex" => Some(TransformFn::Translate(
            parse_length_pct(args.first()?, em, rem, vp)?,
            LengthPct::Px(0.0),
        )),
        "translatey" => Some(TransformFn::Translate(
            LengthPct::Px(0.0),
            parse_length_pct(args.first()?, em, rem, vp)?,
        )),
        "scale" => {
            let sx = parse_num(args.first()?)?;
            let sy = match args.get(1) {
                Some(s) => parse_num(s)?,
                None => sx,
            };
            Some(TransformFn::Scale(sx, sy))
        }
        "scalex" => Some(TransformFn::Scale(parse_num(args.first()?)?, 1.0)),
        "scaley" => Some(TransformFn::Scale(1.0, parse_num(args.first()?)?)),
        "rotate" => Some(TransformFn::Rotate(parse_angle_rad(args.first()?)?)),
        "skew" => {
            let ax = parse_angle_rad(args.first()?)?;
            let ay = match args.get(1) {
                Some(s) => parse_angle_rad(s)?,
                None => 0.0,
            };
            Some(TransformFn::Skew(ax, ay))
        }
        "skewx" => Some(TransformFn::Skew(parse_angle_rad(args.first()?)?, 0.0)),
        "skewy" => Some(TransformFn::Skew(0.0, parse_angle_rad(args.first()?)?)),
        "matrix" => {
            if args.len() != 6 {
                return None;
            }
            let mut m = [0.0f32; 6];
            for (i, a) in args.iter().enumerate() {
                m[i] = parse_num(a)?;
            }
            Some(TransformFn::Matrix(m))
        }
        // E148-M1: the functions of CSS Transforms 2.
        "rotatez" => Some(TransformFn::Rotate(parse_angle_rad(args.first()?)?)),
        name => parse_space_fn(name, &args, em, rem, vp).map(SpaceFn::plain),
    }
}

/// E148-M1: a function that can leave the plane.
fn parse_space_fn(name: &str, args: &[String], em: f32, rem: f32, vp: Viewport) -> Option<SpaceFn> {
    let length = |s: &String| match parse_length_pct(s, em, rem, vp)? {
        LengthPct::Px(v) => Some(v),
        _ => None,
    };
    let zero = LengthPct::Px(0.0);
    let axis = |x, y, z, a: &String| Some(SpaceFn::Rotate([x, y, z], parse_angle_rad(a)?));
    match (name, args) {
        ("translate3d", [x, y, z]) => Some(SpaceFn::Translate(
            parse_length_pct(x, em, rem, vp)?,
            parse_length_pct(y, em, rem, vp)?,
            length(z)?,
        )),
        ("translatez", [z]) => Some(SpaceFn::Translate(zero, zero, length(z)?)),
        ("scale3d", [x, y, z]) => Some(SpaceFn::Scale(parse_num(x)?, parse_num(y)?, parse_num(z)?)),
        ("scalez", [z]) => Some(SpaceFn::Scale(1.0, 1.0, parse_num(z)?)),
        ("rotatex", [a]) => axis(1.0, 0.0, 0.0, a),
        ("rotatey", [a]) => axis(0.0, 1.0, 0.0, a),
        ("rotate3d", [x, y, z, a]) => axis(parse_num(x)?, parse_num(y)?, parse_num(z)?, a),
        ("perspective", [d]) if d.trim().eq_ignore_ascii_case("none") => {
            Some(SpaceFn::Perspective(f32::INFINITY))
        }
        ("perspective", [d]) => length(d).filter(|d| *d >= 0.0).map(SpaceFn::Perspective),
        ("matrix3d", args) => {
            let m: Option<Vec<f32>> = args.iter().map(|a| parse_num(a)).collect();
            m?.try_into().ok().map(SpaceFn::Matrix)
        }
        _ => None,
    }
}

/// `<number>` (bare): "2", "1.5", "-0.5".
fn parse_num(s: &str) -> Option<f32> {
    let plain = s.trim().parse::<f32>().ok().filter(|v| v.is_finite());
    // E148-M1: or a math function.
    let math = || starfish_css::serialize_specified_math(s.trim());
    let of = |v: f32| if v.is_nan() { 0.0 } else { v }; // CSS Values 4 §10.9
    plain.or_else(|| math()?.strip_prefix("calc(")?.strip_suffix(')')?.parse().ok().map(of))
}

// --- individual transform properties (E45-M1) ---

/// True if `comps` is exactly the keyword `none`.
fn is_none_kw(comps: &[Component]) -> bool {
    matches!(comps, [Component::Keyword(k)] if k.eq_ignore_ascii_case("none"))
}

/// Get a mutable ref to the box's [`IndividualTransform`], creating it (boxed)
/// on first use so `ComputedStyle` stays one pointer wide when unset.
fn individual_transform_mut(style: &mut ComputedStyle) -> &mut IndividualTransform {
    style.individual_transform.get_or_insert_with(Box::default)
}

/// One `Component` → [`LengthPct`] (lengths/percentages, `0` allowed).
pub(crate) fn comp_length_pct(c: &Component, em: f32, rem: f32, vp: Viewport) -> Option<LengthPct> {
    match c {
        Component::Dimension { value, unit } => match unit.as_str() {
            "px" => Some(LengthPct::Px(*value)),
            "%" => Some(LengthPct::Percent(*value)),
            "em" => Some(LengthPct::Px(*value * em)),
            "rem" => Some(LengthPct::Px(*value * rem)),
            "vw" => Some(LengthPct::Px(*value / 100.0 * vp.width)),
            "vh" => Some(LengthPct::Px(*value / 100.0 * vp.height)),
            "vmin" => Some(LengthPct::Px(*value / 100.0 * vp.width.min(vp.height))),
            "vmax" => Some(LengthPct::Px(*value / 100.0 * vp.width.max(vp.height))),
            u => crate::calc::extra_unit_px(u, em, vp).map(|f| LengthPct::Px(*value * f)), // E107-M5
        },
        // E108-M9
        // shortcut: not `min(50%, 10px)`, which needs the box; keep the
        // `MathExpr` when a page places something with it.
        Component::Function { name, raw_args } if crate::calc::is_math_fn(name) => {
            match crate::calc::eval_math_fn(name, raw_args, em, rem, vp)? {
                Length::Px(v) => Some(LengthPct::Px(v)),
                Length::Percent(p) => Some(LengthPct::Percent(p)),
                Length::Calc { px, percent } => Some(LengthPct::Calc { px, percent }),
                _ => None,
            }
        }
        Component::Number(n) if *n == 0.0 => Some(LengthPct::Px(0.0)),
        _ => None,
    }
}

/// `translate: <x> [<y> [<z>]?]?`. y and z default to 0.
fn parse_translate(
    comps: &[Component],
    em: f32,
    rem: f32,
    vp: Viewport,
) -> Option<(LengthPct, LengthPct, Option<f32>)> {
    let mut it = comps.iter();
    let x = comp_length_pct(it.next()?, em, rem, vp)?;
    let y = match it.next() {
        Some(c) => comp_length_pct(c, em, rem, vp)?,
        None => LengthPct::Px(0.0),
    };
    let z = match it.next().map(|c| comp_length_pct(c, em, rem, vp)) {
        Some(Some(LengthPct::Px(z))) => Some(z).filter(|z| *z != 0.0),
        Some(_) => return None,
        None => None,
    };
    Some((x, y, z))
}

/// `rotate: <angle> || [ x | y | z | <number>{3} ]`: the angle about the z axis,
/// or about the axis given (E148-M1).
fn parse_rotate(comps: &[Component]) -> Option<(f32, Option<[f32; 3]>)> {
    let (angle, axis) = match comps {
        [a, axis @ ..] if matches!(a, Component::Dimension { .. }) => (comp_angle_rad(a)?, axis),
        [axis @ .., a] => (comp_angle_rad(a)?, axis),
        [] => return None,
    };
    let number = |c: &Component| if let Component::Number(n) = c { Some(*n) } else { None };
    Some(match axis {
        [] => (angle, None),
        [Component::Keyword(k)] => match k.to_ascii_lowercase().as_str() {
            "x" => (angle, Some([1.0, 0.0, 0.0])),
            "y" => (angle, Some([0.0, 1.0, 0.0])),
            "z" => (angle, None),
            _ => return None,
        },
        [x, y, z] => match (number(x)?, number(y)?, number(z)?) {
            (0.0, 0.0, z) if z != 0.0 => (angle * z.signum(), None),
            (x, y, z) => (angle, Some([x, y, z])),
        },
        _ => return None,
    })
}

/// `scale: <sx> [<sy> [<sz>]?]?`. Numbers or percentages; sy defaults to sx.
fn parse_scale(comps: &[Component]) -> Option<(f32, f32, Option<f32>)> {
    let mut it = comps.iter();
    let sx = comp_scale_num(it.next()?)?;
    let sy = match it.next() {
        Some(c) => comp_scale_num(c)?,
        None => sx,
    };
    let sz = it.next().map(comp_scale_num);
    Some((sx, sy, if let Some(z) = sz { Some(z?).filter(|z| *z != 1.0) } else { None }))
}

/// One `Component` → a unitless scale factor (`%` → /100).
fn comp_scale_num(c: &Component) -> Option<f32> {
    match c {
        Component::Number(n) => Some(*n),
        Component::Dimension { value, unit } if unit == "%" => Some(*value / 100.0),
        _ => None,
    }
}

/// One `Component` → an angle in RADIANS (mirrors [`parse_angle_rad`]).
fn comp_angle_rad(c: &Component) -> Option<f32> {
    match c {
        Component::Number(n) if *n == 0.0 => Some(0.0),
        Component::Dimension { value, unit } => match unit.to_ascii_lowercase().as_str() {
            "deg" => Some(value.to_radians()),
            "rad" => Some(*value),
            "grad" => Some(value * std::f32::consts::PI / 200.0),
            "turn" => Some(value * std::f32::consts::TAU),
            _ => None,
        },
        _ => None,
    }
}

// --- blend modes (E21-M2) ---

/// Map a `mix-blend-mode`/`background-blend-mode` keyword to a [`BlendMode`],
/// or `None` for an unknown keyword.
fn blend_mode_kw(k: &str) -> Option<BlendMode> {
    Some(match k.to_ascii_lowercase().as_str() {
        "normal" => BlendMode::Normal,
        "multiply" => BlendMode::Multiply,
        "screen" => BlendMode::Screen,
        "overlay" => BlendMode::Overlay,
        "darken" => BlendMode::Darken,
        "lighten" => BlendMode::Lighten,
        "color-dodge" => BlendMode::ColorDodge,
        "color-burn" => BlendMode::ColorBurn,
        "hard-light" => BlendMode::HardLight,
        "soft-light" => BlendMode::SoftLight,
        "difference" => BlendMode::Difference,
        "exclusion" => BlendMode::Exclusion,
        "hue" => BlendMode::Hue,
        "saturation" => BlendMode::Saturation,
        "color" => BlendMode::Color,
        "luminosity" => BlendMode::Luminosity,
        _ => return None,
    })
}

// --- filter (E21-M1) ---

/// `none` → empty list; else parse each `Function` left-to-right. An
/// unrecognized / malformed function is skipped (lenient). Returns `None` (leave
/// unchanged) only when nothing parseable is present and it isn't `none`.
/// Mirrors `parse_transform`.
fn parse_filter(comps: &[Component], color: Rgba) -> Option<Vec<FilterFn>> {
    if let [Component::Keyword(k)] = comps {
        if k.eq_ignore_ascii_case("none") {
            return Some(Vec::new());
        }
    }
    let mut out = Vec::new();
    for c in comps {
        if let Component::Function { name, raw_args } = c {
            if let Some(f) = parse_filter_fn(name, raw_args, color) {
                out.push(f);
            }
        }
    }
    if out.is_empty() {
        None
    } else {
        Some(out)
    }
}

/// One `name(raw_args)` → a `FilterFn`. Args split on top-level commas.
fn parse_filter_fn(name: &str, raw: &str, color: Rgba) -> Option<FilterFn> {
    let args = split_top_level_commas(raw);
    let first = args.first().map(|s| s.trim());
    match name.to_ascii_lowercase().as_str() {
        "blur" => {
            // Only px lengths (and bare 0). Default 0 if absent.
            let px = match first {
                None | Some("") => 0.0,
                Some(s) => match s.strip_suffix("px") {
                    Some(n) => n.trim().parse::<f32>().ok()?,
                    None if s == "0" => 0.0,
                    None => return None,
                },
            };
            Some(FilterFn::Blur(px.max(0.0)))
        }
        "brightness" => Some(FilterFn::Brightness(parse_amount(first).unwrap_or(1.0))),
        "contrast" => Some(FilterFn::Contrast(parse_amount(first).unwrap_or(1.0))),
        "saturate" => Some(FilterFn::Saturate(parse_amount(first).unwrap_or(1.0))),
        "grayscale" => Some(FilterFn::Grayscale(
            parse_amount(first).unwrap_or(1.0).clamp(0.0, 1.0),
        )),
        "sepia" => Some(FilterFn::Sepia(
            parse_amount(first).unwrap_or(1.0).clamp(0.0, 1.0),
        )),
        "invert" => Some(FilterFn::Invert(
            parse_amount(first).unwrap_or(1.0).clamp(0.0, 1.0),
        )),
        "opacity" => Some(FilterFn::Opacity(
            parse_amount(first).unwrap_or(1.0).clamp(0.0, 1.0),
        )),
        "hue-rotate" => Some(FilterFn::HueRotate(
            first.and_then(parse_angle_rad).unwrap_or(0.0),
        )),
        "drop-shadow" => parse_drop_shadow(raw, color),
        "url" => Some(FilterFn::Url(strip_quotes(raw))), // E100-M2
        _ => None,
    }
}

/// A filter `<number-percentage>`: `"50%"` → 0.5, `"1.2"` → 1.2. `None` keeps the
/// caller's default.
fn parse_amount(s: Option<&str>) -> Option<f32> {
    let s = s?.trim();
    if let Some(p) = s.strip_suffix('%') {
        return p.trim().parse::<f32>().ok().map(|v| v / 100.0);
    }
    s.parse::<f32>().ok()
}

/// `drop-shadow(<dx> <dy> <blur>? <color>?)`. Collects 2–3 px lengths and the
/// first color (default `color`). Mirrors `parse_box_shadow` but on the re-parsed
/// function args (so colors resolve). `None` if fewer than 2 lengths.
fn parse_drop_shadow(raw: &str, mut color: Rgba) -> Option<FilterFn> {
    let comps = parse_component_values(raw);
    let mut lengths: Vec<f32> = Vec::new();
    for c in &comps {
        match c {
            Component::Dimension { value, unit } if unit == "px" => lengths.push(*value),
            Component::Number(n) if *n == 0.0 => lengths.push(0.0),
            Component::Color(rgba) => color = *rgba,
            _ => {}
        }
    }
    match lengths.as_slice() {
        [dx, dy] => Some(FilterFn::DropShadow {
            dx: *dx,
            dy: *dy,
            blur: 0.0,
            color,
        }),
        [dx, dy, blur, ..] => Some(FilterFn::DropShadow {
            dx: *dx,
            dy: *dy,
            blur: blur.max(0.0),
            color,
        }),
        _ => None,
    }
}

/// `<length-percentage>`: "20px"|"%"|"em"|"rem"; a bare "0" → Px(0).
fn parse_length_pct(s: &str, em: f32, rem: f32, vp: Viewport) -> Option<LengthPct> {
    match parse_component_values(s.trim()).as_slice() {
        [c] => comp_length_pct(c, em, rem, vp),
        _ => None,
    }
}

/// `<angle>` → RADIANS. deg/rad/turn/grad. (`grad`/`turn` tested before `rad`.)
pub(crate) fn parse_angle_rad(s: &str) -> Option<f32> {
    let t = s.trim().to_ascii_lowercase();
    let pick = |suf: &str| {
        t.strip_suffix(suf)
            .and_then(|n| n.trim().parse::<f32>().ok())
    };
    if let Some(v) = pick("grad") {
        return Some(v * std::f32::consts::PI / 200.0);
    }
    if let Some(v) = pick("turn") {
        return Some(v * std::f32::consts::TAU);
    }
    if let Some(v) = pick("rad") {
        return Some(v);
    }
    if let Some(v) = pick("deg") {
        return Some(v.to_radians());
    }
    if t == "0" {
        return Some(0.0);
    }
    // E109-M3: a math function of angles (`calc(45deg + .25turn)`).
    let math = starfish_css::serialize_specified_math(&t)?;
    let deg: f32 = math.strip_prefix("calc(")?.strip_suffix("deg)")?.parse().ok()?;
    Some(deg.to_radians())
}

/// `transform-origin: <position> <length>?`. Delegates to the axis-aware
/// `parse_position` (E49-M3), so `transform-origin: bottom right` resolves
/// correctly.
fn parse_transform_origin(
    comps: &[Component],
    em: f32,
    rem: f32,
    vp: Viewport,
) -> Option<(LengthPct, LengthPct, f32)> {
    let (xy, z) = comps.split_at(comps.len().min(2));
    let (x, y) = parse_position(xy, em, rem, vp)?;
    match z {
        [] => Some((x, y, 0.0)),
        [z] => match comp_length_pct(z, em, rem, vp)? {
            LengthPct::Px(z) => Some((x, y, z)),
            _ => None,
        },
        _ => None,
    }
}

/// E49-M3: axis-aware `<position>` parser, shared by `background-position`,
/// `mask-position`, `object-position`, `transform-origin`, and gradient `at`.
/// Each value is classified by axis: `left`/`right` → x, `top`/`bottom` → y,
/// `center` and `<length>`/`<percentage>` are axis-free. Axis-specific keywords
/// land on their axis (so `bottom right` == `right bottom`); axis-free values
/// fill the remaining slots in source order (first → x, second → y). Defaults:
/// a single value pairs with `center`; two free values map positionally.
pub(crate) fn parse_position(
    comps: &[Component],
    em: f32,
    rem: f32,
    vp: Viewport,
) -> Option<(LengthPct, LengthPct)> {
    // Each slot: (value, axis) where axis is Some(false)=x, Some(true)=y, None=free.
    let mut slots: Vec<(LengthPct, Option<bool>)> = Vec::new();
    let length = |c: &Component| comp_length_pct(c, em, rem, vp);
    let is_edge = |c: &Component| {
        matches!(c, Component::Keyword(k) if ["left", "right", "top", "bottom", "center"]
            .iter()
            .any(|e| k.eq_ignore_ascii_case(e)))
    };
    // E92-M7: edge offsets exist only in the 3- / 4-value syntax.
    let offsets = comps
        .iter()
        .filter(|c| length(c).is_some() || is_edge(c))
        .count()
        >= 3;
    let mut it = comps.iter().peekable();
    while let Some(c) = it.next() {
        if let Some(lp) = length(c) {
            slots.push((lp, None));
        } else if let Component::Keyword(k) = c {
            let edge = match k.to_ascii_lowercase().as_str() {
                "left" => Some((false, false)),
                "right" => Some((false, true)),
                "top" => Some((true, false)),
                "bottom" => Some((true, true)),
                "center" => {
                    slots.push((LengthPct::Percent(50.0), None));
                    None
                }
                _ => None,
            };
            if let Some((axis, far)) = edge {
                // E92-M7: the 3- / 4-value form `right 10% center` — an edge
                // keyword followed by its offset from that edge.
                let off = it.peek().and_then(|c| length(c)).filter(|_| offsets);
                if off.is_some() {
                    it.next();
                }
                let v = match (far, off.map(LengthPct::parts)) {
                    (false, _) => off.unwrap_or(LengthPct::Percent(0.0)),
                    (true, None) => LengthPct::Percent(100.0),
                    (true, Some((0.0, p))) => LengthPct::Percent(100.0 - p),
                    (true, Some((px, p))) => LengthPct::Calc { px: -px, percent: 100.0 - p },
                };
                slots.push((v, Some(axis)));
            }
        }
        if slots.len() == 2 {
            break;
        }
    }
    if slots.is_empty() {
        return None;
    }
    let center = LengthPct::Percent(50.0);
    if slots.len() == 1 {
        let (v, axis) = slots[0];
        return match axis {
            Some(true) => Some((center, v)), // a lone y-keyword → x = center
            _ => Some((v, center)),          // x-keyword / free → y = center
        };
    }
    // Two values. First place axis-specific keywords, then fill free slots into
    // whichever axis remains open, in source order.
    let (mut x, mut y): (Option<LengthPct>, Option<LengthPct>) = (None, None);
    for &(v, axis) in &slots {
        match axis {
            Some(false) => x = Some(v),
            Some(true) => y = Some(v),
            None => {}
        }
    }
    for &(v, axis) in &slots {
        if axis.is_none() {
            if x.is_none() {
                x = Some(v);
            } else if y.is_none() {
                y = Some(v);
            }
        }
    }
    Some((x.unwrap_or(center), y.unwrap_or(center)))
}

/// 1–4 values → `[TL, TR, BR, BL]` via CSS corner expansion, as (px, percent)
/// per corner; E92-M3 keeps a `%` radius for the painter to resolve against the
/// border box. E96-M5: `h / v` also gives the vertical radii — `Some` only when
/// they differ from the horizontal ones (circular corners stay `None`).
#[allow(clippy::type_complexity)]
fn border_radius_shorthand(
    comps: &[Component],
    em_basis: f32,
    rem: f32,
    vp: Viewport,
) -> Option<([f32; 4], [f32; 4], Option<Box<[[f32; 4]; 2]>>)> {
    // a `/` arrives as a raw token and splits horizontal from vertical radii.
    let slash = comps
        .iter()
        .position(|c| matches!(c, Component::Raw(t) if t == "/"));
    let (h, v) = match slash {
        Some(i) => (&comps[..i], Some(&comps[i + 1..])),
        None => (comps, None),
    };
    let (hp, hc) = radius_corners(h, em_basis, rem, vp)?;
    let v = match v {
        Some(v) => Some(radius_corners(v, em_basis, rem, vp)?),
        None => None,
    };
    let v = v.filter(|v| *v != (hp, hc)).map(|(p, c)| Box::new([p, c]));
    Some((hp, hc, v))
}

/// 1–4 px / `%` radii → (px, percent) per corner `[TL, TR, BR, BL]`. Other
/// values are ignored.
fn radius_corners(
    comps: &[Component],
    em_basis: f32,
    rem: f32,
    vp: Viewport,
) -> Option<([f32; 4], [f32; 4])> {
    let mut vals = Vec::with_capacity(4);
    for c in comps {
        let one = std::slice::from_ref(c);
        if let Some(px) = as_px_with(one, em_basis, rem, vp) {
            vals.push((px.max(0.0), 0.0));
        } else if let Some(p) = single_percent(one) {
            vals.push((0.0, p.max(0.0)));
        }
    }
    let [a, b, c, d] = match vals.as_slice() {
        [a] => [*a, *a, *a, *a],
        [a, b] => [*a, *b, *a, *b],
        [a, b, c] => [*a, *b, *c, *b],
        [a, b, c, d] => [*a, *b, *c, *d],
        _ => return None,
    };
    Some(([a.0, b.0, c.0, d.0], [a.1, b.1, c.1, d.1]))
}

/// E95-M3: `none` | `<shadow>#`, each `inset? && <offset-x> <offset-y> <blur>?
/// <spread>? && <color>?`. `Some(empty)` for `none`; `None` (declaration
/// ignored) if any layer is invalid.
fn parse_box_shadow(
    comps: &[Component],
    em_basis: f32,
    rem: f32,
    vp: Viewport,
    color: Rgba,
) -> Option<Vec<BoxShadow>> {
    if let [Component::Keyword(k)] = comps {
        if k.eq_ignore_ascii_case("none") {
            return Some(Vec::new());
        }
    }
    split_layers(comps)
        .into_iter()
        .map(|layer| parse_one_box_shadow(layer, em_basis, rem, vp, color))
        .collect()
}

fn parse_one_box_shadow(
    comps: &[Component],
    em_basis: f32,
    rem: f32,
    vp: Viewport,
    mut color: Rgba, // used if the layer names none
) -> Option<BoxShadow> {
    let mut lengths = Vec::new();
    let mut inset = false;
    for c in comps {
        match c {
            Component::Dimension { .. } | Component::Number(_) => {
                if let Some(px) = as_px_with(std::slice::from_ref(c), em_basis, rem, vp) {
                    lengths.push(px);
                }
            }
            Component::Color(rgba) => color = *rgba,
            Component::Keyword(k) if k.eq_ignore_ascii_case("none") => return None,
            Component::Keyword(k) if k.eq_ignore_ascii_case("inset") => inset = true,
            _ => {}
        }
    }
    let (x, y, blur, spread) = match lengths.as_slice() {
        [x, y] => (*x, *y, 0.0, 0.0),
        [x, y, b] => (*x, *y, *b, 0.0),
        [x, y, b, s] => (*x, *y, *b, *s),
        _ => return None,
    };
    Some(BoxShadow {
        offset_x: x,
        offset_y: y,
        blur,
        spread,
        color,
        inset,
    })
}

/// `text-shadow: none | [<offset-x> <offset-y> <blur>? || <color>]#` — no
/// spread (E16-M3). `none` → empty; E96-M5 keeps every layer in source order,
/// `None` (declaration ignored) if any layer is invalid. Default color: `color`.
fn parse_text_shadow(
    comps: &[Component],
    em_basis: f32,
    rem: f32,
    vp: Viewport,
    color: Rgba,
) -> Option<Vec<TextShadow>> {
    if let [Component::Keyword(k)] = comps {
        if k.eq_ignore_ascii_case("none") {
            return Some(Vec::new());
        }
    }
    split_layers(comps)
        .into_iter()
        .map(|layer| parse_one_text_shadow(layer, em_basis, rem, vp, color))
        .collect()
}

fn parse_one_text_shadow(
    layer: &[Component],
    em_basis: f32,
    rem: f32,
    vp: Viewport,
    mut color: Rgba, // used if the layer names none
) -> Option<TextShadow> {
    let mut lengths = Vec::new();
    let mut color_set = false;
    for c in layer {
        match c {
            Component::Dimension { .. } | Component::Number(_) => {
                if let Some(px) = as_px_with(std::slice::from_ref(c), em_basis, rem, vp) {
                    if lengths.len() < 3 {
                        lengths.push(px);
                    }
                }
            }
            Component::Color(rgba) if !color_set => {
                color = *rgba;
                color_set = true;
            }
            _ => {}
        }
    }
    match lengths.as_slice() {
        [x, y] => Some(TextShadow {
            offset_x: *x,
            offset_y: *y,
            blur: 0.0,
            color,
        }),
        [x, y, b] => Some(TextShadow {
            offset_x: *x,
            offset_y: *y,
            blur: *b,
            color,
        }),
        _ => None,
    }
}

fn as_display(comps: &[Component]) -> Option<Display> {
    match comps {
        [Component::Keyword(k)] => match k.to_ascii_lowercase().as_str() {
            "block" => Some(Display::Block),
            "inline" => Some(Display::Inline),
            "inline-block" => Some(Display::InlineBlock),
            "flex" => Some(Display::Flex),
            "inline-flex" => Some(Display::InlineFlex),
            "grid" => Some(Display::Grid),
            "inline-grid" => Some(Display::InlineGrid),
            "table" => Some(Display::Table),
            "inline-table" => Some(Display::InlineTable),
            "table-row-group" => Some(Display::TableRowGroup),
            "table-header-group" => Some(Display::TableHeaderGroup),
            "table-footer-group" => Some(Display::TableFooterGroup),
            "table-caption" => Some(Display::TableCaption),
            "table-column" => Some(Display::TableColumn),
            "table-column-group" => Some(Display::TableColumnGroup),
            "table-row" => Some(Display::TableRow),
            "table-cell" => Some(Display::TableCell),
            "contents" => Some(Display::Contents), // E34-M1
            "flow-root" => Some(Display::FlowRoot), // E34-M2
            // E34-M3: lone inner / legacy keywords degrade to block-flow.
            "flow" | "run-in" => Some(Display::Block),
            "none" => Some(Display::None),
            _ => None,
        },
        // E34-M3: `display: <outer> <inner>` two-value syntax → legacy value.
        // Either order is accepted; the outer is block/inline/run-in, the inner
        // flow/flow-root/flex/grid/table. `list-item` combos are not modelled.
        [Component::Keyword(a), Component::Keyword(b)] => {
            let (a, b) = (a.to_ascii_lowercase(), b.to_ascii_lowercase());
            let is_outer = |s: &str| matches!(s, "block" | "inline" | "run-in");
            let (outer, inner) = if is_outer(&a) { (a, b) } else { (b, a) };
            if !is_outer(&outer) {
                return None; // E141-M2: `flex inline-flex`
            }
            let inline = outer == "inline";
            match inner.as_str() {
                "flow" => Some(if inline { Display::Inline } else { Display::Block }),
                "flow-root" => Some(if inline {
                    Display::InlineBlock
                } else {
                    Display::FlowRoot
                }),
                "flex" => Some(if inline { Display::InlineFlex } else { Display::Flex }),
                "grid" => Some(if inline { Display::InlineGrid } else { Display::Grid }),
                "table" => Some(if inline { Display::InlineTable } else { Display::Table }),
                _ => None,
            }
        }
        _ => None,
    }
}

fn flex_direction_of(comps: &[Component]) -> Option<FlexDirection> {
    match comps {
        [Component::Keyword(k)] => match k.to_ascii_lowercase().as_str() {
            "row" => Some(FlexDirection::Row),
            "row-reverse" => Some(FlexDirection::RowReverse),
            "column" => Some(FlexDirection::Column),
            "column-reverse" => Some(FlexDirection::ColumnReverse),
            _ => None,
        },
        _ => None,
    }
}

fn flex_wrap_of(comps: &[Component]) -> Option<FlexWrap> {
    match comps {
        [Component::Keyword(k)] => match k.to_ascii_lowercase().as_str() {
            "nowrap" => Some(FlexWrap::Nowrap),
            "wrap" => Some(FlexWrap::Wrap),
            "wrap-reverse" => Some(FlexWrap::WrapReverse),
            _ => None,
        },
        _ => None,
    }
}

fn justify_content_of(comps: &[Component], justify: bool) -> Option<JustifyContent> {
    let (safe, comps) = overflow_position(comps);
    let side = |k: &str| k.eq_ignore_ascii_case("left") || k.eq_ignore_ascii_case("right");
    match comps {
        [Component::Keyword(k)] if !justify && side(k) => None, // E202-M3
        // E203-M3: what they fall back to: the content has no others beside it.
        [Component::Keyword(b)] if !justify && b.eq_ignore_ascii_case("baseline") => Some(JustifyContent::FlexStart),
        [Component::Keyword(k), Component::Keyword(b)] if !justify && b.eq_ignore_ascii_case("baseline") => {
            match k.to_ascii_lowercase().as_str() {
                "first" => Some(JustifyContent::FlexStart),
                "last" => Some(JustifyContent::SafeEnd),
                _ => None,
            }
        }
        [Component::Keyword(k)] => match k.to_ascii_lowercase().as_str() {
            "normal" | "stretch" => Some(JustifyContent::Normal),
            "flex-start" => Some(JustifyContent::FlexStart),
            "start" => Some(JustifyContent::Start),
            "left" => Some(JustifyContent::Left),
            // shortcut: `safe end` and `safe right` are `safe flex-end`; tell them apart when a
            // page has one in a reversed flex container.
            "flex-end" | "end" | "right" if safe => Some(JustifyContent::SafeEnd),
            "center" if safe => Some(JustifyContent::SafeCenter),
            "flex-end" => Some(JustifyContent::FlexEnd),
            "end" => Some(JustifyContent::End),
            "right" => Some(JustifyContent::Right),
            "center" => Some(JustifyContent::Center),
            "space-between" => Some(JustifyContent::SpaceBetween),
            "space-around" => Some(JustifyContent::SpaceAround),
            "space-evenly" => Some(JustifyContent::SpaceEvenly),
            _ => None,
        },
        _ => None,
    }
}

/// E202-M3: `left` and `right` are for `justify-items` and `justify-self`.
// shortcut: the items of grids and flex containers do not heed `safe` with `self-start`,
// `self-end`, `left` and `right`; ask `align_self_safe` there when a page needs it.
fn align_items_of(comps: &[Component], justify: bool) -> Option<AlignItems> {
    let (safe, comps) = overflow_position(comps);
    match comps {
        [Component::Keyword(k)] => match k.to_ascii_lowercase().as_str() {
            "normal" => Some(AlignItems::Normal), // E95-M4
            "stretch" => Some(AlignItems::Stretch),
            "flex-start" => Some(AlignItems::FlexStart),
            "start" => Some(AlignItems::Start),
            "flex-end" | "end" if safe => Some(AlignItems::SafeEnd),
            "center" if safe => Some(AlignItems::SafeCenter),
            "flex-end" => Some(AlignItems::FlexEnd),
            "end" => Some(AlignItems::End),
            "center" => Some(AlignItems::Center),
            "self-start" => Some(AlignItems::SelfStart),
            "self-end" => Some(AlignItems::SelfEnd),
            "left" if justify => Some(AlignItems::Left),
            "right" if justify => Some(AlignItems::Right),
            "baseline" => Some(AlignItems::Baseline),
            _ => None,
        },
        // E141-M4
        [Component::Keyword(k), Component::Keyword(b)] if b.eq_ignore_ascii_case("baseline") => {
            match k.to_ascii_lowercase().as_str() {
                "first" => Some(AlignItems::Baseline),
                "last" => Some(AlignItems::LastBaseline),
                _ => None,
            }
        }
        _ => None,
    }
}

fn align_self_of(comps: &[Component], justify: bool) -> Option<AlignSelf> {
    let (safe, comps) = overflow_position(comps);
    match comps {
        [Component::Keyword(k)] => match k.to_ascii_lowercase().as_str() {
            "auto" => Some(AlignSelf::Auto),
            "normal" => Some(AlignSelf::Normal), // E95-M4
            "stretch" => Some(AlignSelf::Stretch),
            "flex-start" => Some(AlignSelf::FlexStart),
            "start" => Some(AlignSelf::Start),
            "flex-end" | "end" if safe => Some(AlignSelf::SafeEnd),
            "center" if safe => Some(AlignSelf::SafeCenter),
            "flex-end" => Some(AlignSelf::FlexEnd),
            "end" => Some(AlignSelf::End),
            "center" => Some(AlignSelf::Center),
            "self-start" => Some(AlignSelf::SelfStart),
            "self-end" => Some(AlignSelf::SelfEnd),
            "left" if justify => Some(AlignSelf::Left),
            "right" if justify => Some(AlignSelf::Right),
            "baseline" => Some(AlignSelf::Baseline),
            _ => None,
        },
        // E141-M4
        [Component::Keyword(k), Component::Keyword(b)] if b.eq_ignore_ascii_case("baseline") => {
            match k.to_ascii_lowercase().as_str() {
                "first" => Some(AlignSelf::Baseline),
                "last" => Some(AlignSelf::LastBaseline),
                _ => None,
            }
        }
        _ => None,
    }
}

/// E132-M1: `comps` without a leading `safe` / `unsafe` (an `<overflow-position>`),
/// and whether it is `safe`.
fn overflow_position(comps: &[Component]) -> (bool, &[Component]) {
    match comps {
        [Component::Keyword(k), Component::Keyword(p)]
            if (k.eq_ignore_ascii_case("safe") || k.eq_ignore_ascii_case("unsafe"))
                && ["center", "start", "end", "self-start", "self-end", "flex-start", "flex-end", "left", "right"]
                    .iter()
                    .any(|w| p.eq_ignore_ascii_case(w)) =>
        {
            (k.eq_ignore_ascii_case("safe"), &comps[1..])
        }
        _ => (false, comps),
    }
}

/// E203-M1: whether `comps` starts with `safe` or with `unsafe`.
fn overflow_word(comps: &[Component]) -> Option<bool> {
    match comps {
        [Component::Keyword(k), _] if k.eq_ignore_ascii_case("safe") => Some(true),
        [Component::Keyword(k), _] if k.eq_ignore_ascii_case("unsafe") => Some(false),
        _ => None,
    }
}

/// A single bare number (used by `flex-grow`/`flex-shrink`).
fn single_number(comps: &[Component]) -> Option<f32> {
    match comps {
        [Component::Number(n)] => Some(*n),
        _ => None,
    }
}

/// E200-M2: what a math function gives is brought into `[0,∞]` (CSS Values 4 §10.12).
fn in_range(l: Length, comps: &[Component]) -> Length {
    match (l, comps) {
        (Length::Px(v), [Component::Function { .. }]) => Length::Px(v.max(0.0)),
        (Length::Percent(v), [Component::Function { .. }]) => Length::Percent(v.max(0.0)),
        (l, _) => l,
    }
}

/// `column-width` or `column-height`; none is negative.
fn column_size(comps: &[Component], em_basis: f32, rem: f32, vp: Viewport) -> Option<Length> {
    let size = in_range(as_length(comps, em_basis, rem, vp)?, comps);
    (!matches!(size, Length::Px(px) if px < 0.0)).then_some(size)
}

/// One value of `gap`. E141-M3: `normal` is `Length::Auto`.
fn gap_of(comps: &[Component], em_basis: f32, rem: f32, vp: Viewport) -> Option<Length> {
    match comps {
        [Component::Keyword(k)] if k.eq_ignore_ascii_case("normal") => Some(Length::Auto),
        _ => as_length_no_auto(comps, em_basis, rem, vp)
            .map(|l| in_range(l, comps))
            .filter(|l| !matches!(l, Length::Px(v) | Length::Percent(v) if *v < 0.0)), // E203-M4
    }
}

/// `flex` shorthand. Sets flex_grow / flex_shrink / flex_basis together.
fn apply_flex_shorthand(
    style: &mut ComputedStyle,
    comps: &[Component],
    em_basis: f32,
    rem: f32,
    vp: Viewport,
) {
    // keyword forms
    if let [Component::Keyword(k)] = comps {
        match k.to_ascii_lowercase().as_str() {
            "none" => {
                style.flex_grow = 0.0;
                style.flex_shrink = 0.0;
                style.flex_basis = Length::Auto;
                return;
            }
            "auto" => {
                style.flex_grow = 1.0;
                style.flex_shrink = 1.0;
                style.flex_basis = Length::Auto;
                return;
            }
            "initial" => {
                style.flex_grow = 0.0;
                style.flex_shrink = 1.0;
                style.flex_basis = Length::Auto;
                return;
            }
            _ => {}
        }
    }
    // numeric / length form. A bare `Number` is always a grow/shrink value,
    // never a basis (so `flex: 1` = grow 1, not basis 1px). Only a `Dimension`
    // or the `auto` keyword is treated as the basis. E135-M1: a third number
    // is one only when it is 0; anything else makes the declaration invalid.
    let mut grow: Option<f32> = None;
    let mut shrink: Option<f32> = None;
    let mut basis: Option<Length> = None;
    for c in comps {
        match c {
            Component::Number(n) => {
                if grow.is_some() && basis.is_some() {
                    return; // E141-M2: the basis is not between the factors
                }
                if grow.is_none() {
                    grow = Some(*n);
                } else if shrink.is_none() {
                    shrink = Some(*n);
                } else if *n == 0.0 && basis.is_none() {
                    basis = Some(Length::Px(0.0));
                } else {
                    return;
                }
            }
            c => match as_basis(std::slice::from_ref(c), em_basis, rem, vp) {
                Some(l) if basis.is_none() => basis = Some(l),
                _ => return,
            },
        }
    }
    if grow.is_some() || shrink.is_some() || basis.is_some() {
        style.flex_grow = grow.unwrap_or(0.0).max(0.0);
        style.flex_shrink = shrink.unwrap_or(1.0).max(0.0);
        // E141-M2: an omitted basis is `0%`, the content's size where the
        // container has no definite size.
        style.flex_basis = basis.unwrap_or(Length::Percent(0.0));
    }
}

/// `gap` shorthand (`gap: <row> [<column>]`; one value sets both).
fn apply_gap_shorthand(
    style: &mut ComputedStyle,
    comps: &[Component],
    em_basis: f32,
    rem: f32,
    vp: Viewport,
) {
    let mut lens = Vec::with_capacity(2);
    for c in comps {
        if let Some(l) = gap_of(std::slice::from_ref(c), em_basis, rem, vp) {
            lens.push(l);
        }
    }
    match lens.as_slice() {
        [g] => {
            style.row_gap = g.clone();
            style.column_gap = g.clone();
        }
        [r, c, ..] => {
            style.row_gap = r.clone();
            style.column_gap = c.clone();
        }
        [] => {}
    }
}

/// `border-spacing: <length> [<length>]`. One value → both axes; two → (h, v).
/// `auto`/percent are invalid here → ignored. (E7-M3)
fn apply_border_spacing(
    style: &mut ComputedStyle,
    comps: &[Component],
    em_basis: f32,
    rem: f32,
    vp: Viewport,
) {
    let mut vals = Vec::with_capacity(2);
    for c in comps {
        if let Some(px) = as_px_with(std::slice::from_ref(c), em_basis, rem, vp) {
            vals.push(px.max(0.0));
        }
    }
    match vals.as_slice() {
        [h] => style.border_spacing = (*h, *h),
        [h, v, ..] => style.border_spacing = (*h, *v),
        [] => {}
    }
}

fn border_collapse_of(comps: &[Component]) -> Option<BorderCollapse> {
    match comps {
        [Component::Keyword(k)] => match k.to_ascii_lowercase().as_str() {
            "separate" => Some(BorderCollapse::Separate),
            "collapse" => Some(BorderCollapse::Collapse),
            _ => None,
        },
        _ => None,
    }
}

fn position_of(comps: &[Component]) -> Option<Position> {
    match comps {
        [Component::Keyword(k)] => match k.to_ascii_lowercase().as_str() {
            "static" => Some(Position::Static),
            "relative" => Some(Position::Relative),
            "absolute" => Some(Position::Absolute),
            "fixed" => Some(Position::Fixed),
            "sticky" => Some(Position::Sticky),
            _ => None,
        },
        _ => None,
    }
}

fn float_of(comps: &[Component]) -> Option<Float> {
    match comps {
        [Component::Keyword(k)] => match k.to_ascii_lowercase().as_str() {
            "none" => Some(Float::None),
            "left" => Some(Float::Left),
            "right" => Some(Float::Right),
            "inline-start" => Some(Float::InlineStart), // E141-M1
            "inline-end" => Some(Float::InlineEnd),
            _ => None,
        },
        _ => None,
    }
}

fn clear_of(comps: &[Component]) -> Option<Clear> {
    match comps {
        [Component::Keyword(k)] => match k.to_ascii_lowercase().as_str() {
            "none" => Some(Clear::None),
            "left" => Some(Clear::Left),
            "right" => Some(Clear::Right),
            "both" => Some(Clear::Both),
            "inline-start" => Some(Clear::InlineStart), // E141-M1
            "inline-end" => Some(Clear::InlineEnd),
            _ => None,
        },
        _ => None,
    }
}

/// The one or two keywords of `overflow`.
fn overflow_of(comps: &[Component]) -> Option<(Overflow, Option<Overflow>)> {
    let of = |c: &Component| match c {
        Component::Keyword(k) => Some(match k.to_ascii_lowercase().as_str() {
            "visible" => Overflow::Visible,
            "hidden" => Overflow::Hidden,
            "clip" => Overflow::Clip,
            "scroll" => Overflow::Scroll,
            "auto" | "overlay" => Overflow::Auto,
            _ => return None,
        }),
        _ => None,
    };
    match comps {
        [one] => Some((of(one)?, None)),
        [x, y] => Some((of(x)?, Some(of(y)?))),
        _ => None,
    }
}

fn text_overflow_of(comps: &[Component]) -> Option<TextOverflow> {
    match comps {
        [Component::Keyword(k)] => match k.to_ascii_lowercase().as_str() {
            "clip" => Some(TextOverflow::Clip),
            "ellipsis" => Some(TextOverflow::Ellipsis),
            _ => None,
        },
        _ => None,
    }
}

/// E37-M3: `scrollbar-width` → `auto` | `thin` | `none`. Unknown → None.
fn scrollbar_width_of(comps: &[Component]) -> Option<ScrollbarWidth> {
    match comps {
        [Component::Keyword(k)] => match k.to_ascii_lowercase().as_str() {
            "auto" => Some(ScrollbarWidth::Auto),
            "thin" => Some(ScrollbarWidth::Thin),
            "none" => Some(ScrollbarWidth::None),
            _ => None,
        },
        _ => None,
    }
}

/// E60-M1: `scrollbar-gutter` → `auto` | `stable` | `stable both-edges`.
/// Order-insensitive; unknown → None (leaves the default).
fn scrollbar_gutter_of(comps: &[Component]) -> Option<ScrollbarGutter> {
    let mut stable = false;
    let mut both = false;
    for c in comps {
        match c {
            Component::Keyword(k) => match k.to_ascii_lowercase().as_str() {
                "auto" => return Some(ScrollbarGutter::Auto),
                "stable" => stable = true,
                "both-edges" => both = true,
                _ => return None,
            },
            _ => return None,
        }
    }
    if !stable {
        return None;
    }
    Some(if both {
        ScrollbarGutter::StableBothEdges
    } else {
        ScrollbarGutter::Stable
    })
}

/// E37-M3: `scrollbar-color: <thumb> <track>`. Two colors → `(thumb, track)`.
/// Fewer than two colors (or the `auto` keyword) leaves the default → None.
fn scrollbar_color_of(comps: &[Component]) -> Option<(Rgba, Rgba)> {
    let mut colors = comps.iter().filter_map(|c| match c {
        Component::Color(rgba) => Some(*rgba),
        Component::Keyword(k) if k.eq_ignore_ascii_case("transparent") => Some(TRANSPARENT),
        _ => None,
    });
    let thumb = colors.next()?;
    let track = colors.next()?;
    Some((thumb, track))
}

/// E37-M3: join the value's keywords into a single space-separated string (for
/// the parse-and-store scroll-snap / scroll-behavior properties). None if empty.
fn keywords_string(comps: &[Component]) -> Option<String> {
    let parts: Vec<String> = comps
        .iter()
        .filter_map(|c| match c {
            Component::Keyword(k) => Some(k.to_ascii_lowercase()),
            _ => None,
        })
        .collect();
    if parts.is_empty() {
        None
    } else {
        Some(parts.join(" "))
    }
}

fn style_keyword(k: &str) -> BorderStyle {
    match k.to_ascii_lowercase().as_str() {
        "none" => BorderStyle::None,
        "hidden" => BorderStyle::Hidden,
        "dashed" => BorderStyle::Dashed,
        "dotted" => BorderStyle::Dotted,
        "double" => BorderStyle::Double,
        "groove" => BorderStyle::Groove,
        "ridge" => BorderStyle::Ridge,
        "inset" => BorderStyle::Inset,
        "outset" => BorderStyle::Outset,
        _ => BorderStyle::Solid,
    }
}

fn is_style_keyword(k: &str) -> bool {
    matches!(
        k.to_ascii_lowercase().as_str(),
        "none"
            | "hidden"
            | "solid"
            | "dashed"
            | "dotted"
            | "double"
            | "groove"
            | "ridge"
            | "inset"
            | "outset"
    )
}

fn font_weight_of(comps: &[Component]) -> Option<u16> {
    match comps {
        [Component::Keyword(k)] => match k.to_ascii_lowercase().as_str() {
            "bold" | "bolder" => Some(700),
            "normal" | "lighter" => Some(400),
            _ => None,
        },
        [Component::Number(n)] if (1.0..=1000.0).contains(n) => Some(*n as u16),
        _ => None,
    }
}

fn is_kw(c: &Component, word: &str) -> bool {
    matches!(c, Component::Keyword(k) if k.eq_ignore_ascii_case(word))
}

/// E149-M2: a value of `font-stretch`, in percent.
fn font_stretch_of(c: &Component) -> Option<f32> {
    match c {
        Component::Keyword(k) => starfish_css::font_stretch_keyword(k),
        Component::Dimension { value, unit } if unit == "%" && *value >= 0.0 => Some(*value),
        _ => None,
    }
}

/// E149-M2: the `<angle>` of `oblique <angle>`, in degrees.
fn oblique_angle(c: &Component) -> Option<f32> {
    let Component::Dimension { value, unit } = c else { return None };
    parse_angle_rad(&format!("{value}{unit}")).map(f32::to_degrees)
}

/// `font-style: normal | italic | oblique [<angle>]`.
fn font_style_of(comps: &[Component]) -> Option<FontStyle> {
    match comps {
        [Component::Keyword(k)] => match k.to_ascii_lowercase().as_str() {
            "normal" => Some(FontStyle::Normal),
            "italic" => Some(FontStyle::Italic),
            "oblique" => Some(FontStyle::Oblique),
            _ => None,
        },
        // `oblique 14deg` → keyword + dimension; treat as Oblique.
        [Component::Keyword(k), ..] if k.eq_ignore_ascii_case("oblique") => {
            Some(FontStyle::Oblique)
        }
        _ => None,
    }
}

/// `font-size` value → px. `em`/`%` resolve against the *parent* font-size.
/// Math functions (calc/min/max/clamp/…) resolve their percent part against
/// the parent font-size — a definite basis — into a plain px (font-size never
/// holds a Calc/Math).
fn font_size_of(comps: &[Component], ctx: EmContext<'_>) -> Option<f32> {
    let (parent, rem, vp) = (ctx.parent_font_size, ctx.root_font_size, ctx.viewport);
    // Absolute / relative size keywords (CSS Fonts 4 §2.5).
    if let [Component::Keyword(k)] = comps {
        return match k.to_ascii_lowercase().as_str() {
            "xx-small" => Some(9.0),
            "x-small" => Some(10.0),
            "small" => Some(13.0),
            "medium" => Some(16.0),
            "large" => Some(18.0),
            "x-large" => Some(24.0),
            "xx-large" => Some(32.0),
            "xxx-large" => Some(48.0),
            "larger" => Some(parent * 1.2),
            "smaller" => Some(parent / 1.2),
            _ => None,
        };
    }
    if let [Component::Function { name, raw_args }] = comps {
        if crate::calc::is_math_fn(name) {
            let px = match crate::calc::eval_math_fn(name, raw_args, parent, rem, vp)? {
                Length::Px(v) => v,
                Length::Percent(p) => p / 100.0 * parent,
                Length::Calc { px, percent } => px + percent / 100.0 * parent,
                Length::Math(m) => m.resolve(parent),
                Length::Auto | Length::Content(_) => return None,
            };
            return Some(px.max(0.0)); // E149-M4
        }
    }
    as_px_with(comps, parent, rem, vp).or_else(|| single_percent(comps).map(|p| parent * p / 100.0))
}

/// E108-M7: whether a `font-size` is an absolute length; `None`: as the parent's
/// is, which it is relative to.
fn size_is_absolute(comps: &[Component]) -> Option<bool> {
    match comps {
        [Component::Keyword(k)] if matches!(k.to_ascii_lowercase().as_str(), "larger" | "smaller") => None,
        [Component::Keyword(_)] => Some(false),
        [Component::Dimension { unit, .. }]
            // E108-M6: not `rem`, which the family does not change (Chrome).
            if matches!(unit.to_ascii_lowercase().as_str(), "em" | "ex" | "ch" | "%") =>
        {
            None
        }
        _ => Some(true),
    }
}

/// E85-M2 `font: [<style> || small-caps || <weight> || <stretch>]? <size>
/// [/ <line-height>]? <family>#`, or one system font keyword. A valid value
/// resets every font longhand it does not mention; an invalid one (no size, no
/// family, junk) is ignored whole.
// shortcut: a repeated prefix part (`bold bold`) is not rejected.
fn apply_font_shorthand(style: &mut ComputedStyle, comps: &[Component], ctx: EmContext<'_>) {
    let mut f = ComputedStyle::initial();
    let system = ["caption", "icon", "menu", "message-box", "small-caption", "status-bar"];
    if let [Component::Keyword(k)] = comps {
        // shortcut: no platform system fonts — a system font is the initial font.
        if system.iter().any(|s| k.eq_ignore_ascii_case(s)) {
            copy_property(style, &f, "font");
            return;
        }
    }
    let mut i = 0;
    while let Some(c) = comps.get(i) {
        let one = std::slice::from_ref(c);
        match c {
            Component::Keyword(k) => match k.to_ascii_lowercase().as_str() {
                "normal" => {}
                _ if font_stretch_of(c).is_some() => {
                    // E149-M2
                    f.set_font_extra(FONT_STRETCH, font_stretch_of(c));
                }
                "small-caps" => f.font_variant_caps = FontVariantCaps::SmallCaps,
                _ => {
                    if let Some(s) = font_style_of(one) {
                        f.font_style = s;
                        let angle = comps.get(i + 1).and_then(oblique_angle);
                        if s == FontStyle::Oblique && angle.is_some() {
                            f.set_font_extra(FONT_SLANT, angle);
                            i += 1;
                        }
                    } else if let Some(w) = font_weight_of(one) {
                        f.font_weight = crate::computed::FontWeight(w);
                    } else {
                        break;
                    }
                }
            },
            Component::Number(n) if (1.0..=1000.0).contains(n) => {
                f.font_weight = crate::computed::FontWeight(*n as u16)
            }
            _ => break,
        }
        i += 1;
    }
    let size = match comps.get(i) {
        // A bare number is a weight, never a size, in the shorthand.
        None | Some(Component::Number(_)) => return,
        Some(c) => match font_size_of(std::slice::from_ref(c), ctx) {
            Some(px) => px,
            None => return,
        },
    };
    let size_of = &comps[i..=i];
    i += 1;
    if matches!(comps.get(i), Some(Component::Raw(s)) if s == "/") {
        let lh = comps.get(i + 1).and_then(|c| {
            line_height_of(std::slice::from_ref(c), size, ctx.root_font_size, ctx.viewport)
        });
        let Some(lh) = lh else { return };
        f.line_height = lh;
        i += 2;
    }
    let family = &comps[i..];
    let name = |c: &Component| {
        matches!(c, Component::Keyword(_) | Component::Str(_) | Component::Comma)
    };
    if !family.iter().all(name) {
        return;
    }
    f.font_family = font_family_of(family);
    if f.font_family.is_empty() {
        return;
    }
    f.font_size = size;
    f.font_size_absolute = size_is_absolute(size_of).unwrap_or(style.font_size_absolute);
    copy_property(style, &f, "font");
}

/// E141-M2: the line height of the `font` shorthand `comps`, when it is in the
/// `em` of the element, whose size another declaration has set.
pub(crate) fn font_line_height(style: &mut ComputedStyle, comps: &[Component], ctx: EmContext<'_>) {
    let slash = comps.iter().position(|c| matches!(c, Component::Raw(s) if s == "/"));
    if let Some(lh @ Component::Dimension { .. }) = slash.and_then(|i| comps.get(i + 1)) {
        let lh = std::slice::from_ref(lh);
        let of = line_height_of(lh, style.font_size, ctx.root_font_size, ctx.viewport);
        style.line_height = of.unwrap_or(style.line_height);
    }
}

fn line_height_of(
    comps: &[Component],
    em_basis: f32,
    rem: f32,
    vp: Viewport,
) -> Option<LineHeight> {
    match comps {
        [Component::Number(n)] => Some(LineHeight::Number(*n)),
        [Component::Keyword(k)] if k.eq_ignore_ascii_case("normal") => Some(LineHeight::Normal),
        [Component::Dimension { value, unit }] => match unit.as_str() {
            "px" => Some(LineHeight::Px(*value)),
            "em" => Some(LineHeight::Px(*value * em_basis)),
            "rem" => Some(LineHeight::Px(*value * rem)),
            "%" => Some(LineHeight::Number(*value / 100.0)),
            "vw" => Some(LineHeight::Px(*value / 100.0 * vp.width)),
            "vh" => Some(LineHeight::Px(*value / 100.0 * vp.height)),
            "vmin" => Some(LineHeight::Px(*value / 100.0 * vp.width.min(vp.height))),
            "vmax" => Some(LineHeight::Px(*value / 100.0 * vp.width.max(vp.height))),
            u => crate::calc::extra_unit_px(u, em_basis, vp).map(|f| LineHeight::Px(*value * f)), // E107-M5
        },
        // E108-M7
        [Component::Function { name, raw_args }] if crate::calc::is_math_fn(name) => {
            match crate::calc::eval_math_fn(name, raw_args, em_basis, rem, vp)? {
                // (E200-M2: what a math function gives is brought into the range.)
                Length::Px(v) => Some(LineHeight::Px(v.max(0.0))),
                Length::Percent(p) => Some(LineHeight::Px((p / 100.0 * em_basis).max(0.0))),
                Length::Calc { px, percent } => Some(LineHeight::Px((px + percent / 100.0 * em_basis).max(0.0))),
                Length::Math(m) => Some(LineHeight::Px(m.resolve(em_basis))),
                Length::Auto | Length::Content(_) => None,
            }
        }
        _ => None,
    }
}

fn text_align_of(comps: &[Component]) -> Option<TextAlign> {
    match comps {
        [Component::Keyword(k)] => match k.to_ascii_lowercase().as_str() {
            "start" => Some(TextAlign::Start),
            "end" => Some(TextAlign::End),
            "left" => Some(TextAlign::Left),
            "right" => Some(TextAlign::Right),
            "center" => Some(TextAlign::Center),
            "justify" => Some(TextAlign::Justify),
            "justify-all" => Some(TextAlign::JustifyAll),
            "match-parent" => Some(TextAlign::MatchParent),
            _ => None,
        },
        _ => None,
    }
}

/// `text-indent: <length-percentage> && hanging? && each-line?`. Negatives allowed; `0` →
/// `Px(0)`.
fn text_indent_of(comps: &[Component], em: f32, rem: f32, vp: Viewport) -> Option<(LengthPct, (bool, bool))> {
    let (mut length, mut hanging, mut each_line) = (None, false, false);
    for c in comps {
        match c {
            c if !hanging && is_kw(c, "hanging") => hanging = true,
            c if !each_line && is_kw(c, "each-line") => each_line = true,
            c if length.is_none() => length = Some(comp_length_pct(c, em, rem, vp)?),
            _ => return None,
        }
    }
    Some((length?, (hanging, each_line)))
}

/// `text-justify: auto|inter-word|none`. `inter-character`/`distribute` fold to
/// `None`-ignored (left unchanged) per the design (E22-M2).
fn text_justify_of(comps: &[Component]) -> Option<TextJustify> {
    match comps {
        [Component::Keyword(k)] => match k.to_ascii_lowercase().as_str() {
            "auto" => Some(TextJustify::Auto),
            "inter-word" => Some(TextJustify::InterWord),
            "none" => Some(TextJustify::None),
            _ => None,
        },
        _ => None,
    }
}

fn direction_of(comps: &[Component]) -> Option<Direction> {
    match comps {
        [Component::Keyword(k)] => match k.to_ascii_lowercase().as_str() {
            "ltr" => Some(Direction::Ltr),
            "rtl" => Some(Direction::Rtl),
            _ => None,
        },
        _ => None,
    }
}

fn writing_mode_of(comps: &[Component]) -> Option<WritingMode> {
    match comps {
        [Component::Keyword(k)] => match k.to_ascii_lowercase().as_str() {
            "horizontal-tb" => Some(WritingMode::HorizontalTb),
            "vertical-rl" => Some(WritingMode::VerticalRl),
            "vertical-lr" => Some(WritingMode::VerticalLr),
            "sideways-rl" => Some(WritingMode::SidewaysRl),
            "sideways-lr" => Some(WritingMode::SidewaysLr),
            _ => None,
        },
        _ => None,
    }
}

/// `container-type` (E25-M1); E225-M1: and whether `scroll-state` is in it.
fn container_type_of(comps: &[Component]) -> (ContainerType, bool) {
    let has = |word: &str| comps.iter().any(|c| is_kw(c, word));
    let size = match (has("size"), has("inline-size")) {
        (true, _) => ContainerType::Size,
        (_, true) => ContainerType::InlineSize,
        _ => ContainerType::Normal,
    };
    (size, has("scroll-state"))
}

/// `container-name` (E25-M1): the names with spaces between, or `None` for
/// `none`/empty.
fn container_name_of(comps: &[Component]) -> Option<String> {
    let names = comps.iter().filter_map(|c| match c {
        Component::Keyword(k) if !k.eq_ignore_ascii_case("none") => Some(k.clone()),
        _ => None,
    });
    names.reduce(|all, name| all + " " + &name)
}

/// `container: <name> [ / <type> ]` shorthand (E25-M1).
fn apply_container_shorthand(style: &mut ComputedStyle, comps: &[Component]) {
    let slash = comps
        .iter()
        .position(|c| matches!(c, Component::Raw(s) if s == "/"));
    let (name_part, type_part) = match slash {
        Some(i) => (&comps[..i], &comps[i + 1..]),
        None => (comps, &[][..]),
    };
    style.container_name = container_name_of(name_part);
    (style.container_type, style.container_scroll) = container_type_of(type_part);
}

// --- E25-M3: place-* shorthands ---

/// The first two keyword components (block-axis value, then inline-axis value).
/// A single value applies to both axes.
pub(crate) fn align_pair(comps: &[Component]) -> Option<(&[Component], &[Component])> {
    // E200-M1: `safe center`, `last baseline` are of two words.
    let two = |c: &Component| ["first", "last", "safe", "unsafe"].iter().any(|k| is_kw(c, k));
    let (first, second) = comps.split_at_checked(1 + usize::from(two(comps.first()?)))?;
    Some((first, if second.is_empty() { first } else { second }))
}

/// `place-content: <align-content> [<justify-content>]`.
fn apply_place_content(style: &mut ComputedStyle, comps: &[Component]) {
    let Some((a, j)) = align_pair(comps) else {
        return;
    };
    if let Some(v) = justify_content_of(a, false) {
        style.align_content = v;
        style.align_content_safe = overflow_word(a);
    }
    // E203-M4: there is no baseline to share on the inline axis: `start`.
    let baseline = a.last().is_some_and(|k| is_kw(k, "baseline")) && comps.len() == a.len();
    if let Some(v) = justify_content_of(j, true).or(baseline.then_some(JustifyContent::FlexStart)) {
        style.justify_content = v;
        style.justify_content_safe = overflow_word(j);
    }
}

/// `place-items: <align-items> [<justify-items>]`.
fn apply_place_items(style: &mut ComputedStyle, comps: &[Component]) {
    let Some((a, j)) = align_pair(comps) else {
        return;
    };
    if let Some(v) = align_items_of(a, false) {
        style.align_items = v;
    }
    if let Some(v) = align_items_of(j, true) {
        style.justify_items = v;
    }
}

/// `place-self: <align-self> [<justify-self>]`.
fn apply_place_self(style: &mut ComputedStyle, comps: &[Component]) {
    let Some((a, j)) = align_pair(comps) else {
        return;
    };
    if let Some(v) = align_self_of(a, false) {
        style.align_self = v;
        style.align_self_safe = overflow_word(a);
    }
    if let Some(v) = align_self_of(j, true) {
        style.justify_self = v;
        style.justify_self_safe = overflow_word(j);
    }
}

// --- E25-M2: logical (flow-relative) properties ---

/// Box-property family for logical → physical mapping.
#[derive(Clone, Copy, PartialEq)]
enum Fam {
    Margin,
    Padding,
    Inset,
}

/// A physical box side.
#[derive(Clone, Copy)]
enum Phys {
    Top,
    Right,
    Bottom,
    Left,
}

/// `inline-size`/`block-size` flavor.
#[derive(Clone, Copy)]
enum SizeKind {
    Main,
    Min,
    Max,
}

/// Map a flow-relative side (inline/block × start/end) to a physical side for
/// the element's writing-mode + direction (E25-M2). Only horizontal-tb +
/// vertical-rl/lr are modeled.
fn map_side(wm: WritingMode, dir: Direction, inline_axis: bool, start: bool) -> Phys {
    if inline_axis {
        // `start` at the low-coordinate side (Left/Top)?
        let low = start == ((dir == Direction::Ltr) != (wm == WritingMode::SidewaysLr));
        match (wm.is_vertical(), low) {
            (false, true) => Phys::Left,
            (false, false) => Phys::Right,
            (true, true) => Phys::Top,
            (true, false) => Phys::Bottom,
        }
    } else {
        // Block axis: top→bottom (h-tb), right→left (*-rl), left→right (*-lr).
        match (wm.is_vertical(), start != wm.from_right()) {
            (false, true) => Phys::Top,
            (false, false) => Phys::Bottom,
            (true, true) => Phys::Left,
            (true, false) => Phys::Right,
        }
    }
}

/// The physical [`Length`] slot for `(fam, phys)`.
fn logical_slot(style: &mut ComputedStyle, fam: Fam, phys: Phys) -> &mut Length {
    match (fam, phys) {
        (Fam::Margin, Phys::Top) => &mut style.margin_top,
        (Fam::Margin, Phys::Right) => &mut style.margin_right,
        (Fam::Margin, Phys::Bottom) => &mut style.margin_bottom,
        (Fam::Margin, Phys::Left) => &mut style.margin_left,
        (Fam::Padding, Phys::Top) => &mut style.padding_top,
        (Fam::Padding, Phys::Right) => &mut style.padding_right,
        (Fam::Padding, Phys::Bottom) => &mut style.padding_bottom,
        (Fam::Padding, Phys::Left) => &mut style.padding_left,
        (Fam::Inset, Phys::Top) => &mut style.top,
        (Fam::Inset, Phys::Right) => &mut style.right,
        (Fam::Inset, Phys::Bottom) => &mut style.bottom,
        (Fam::Inset, Phys::Left) => &mut style.left,
    }
}

/// Resolve `comps` to a length and store it in the physical slot a single
/// logical longhand (`*-inline-start`, …) maps to. Padding can't be auto.
#[allow(clippy::too_many_arguments)]
fn set_logical(
    style: &mut ComputedStyle,
    comps: &[Component],
    em: f32,
    rem: f32,
    vp: Viewport,
    fam: Fam,
    inline_axis: bool,
    start: bool,
) {
    let len = if fam == Fam::Padding {
        as_length_no_auto(comps, em, rem, vp)
    } else {
        as_length(comps, em, rem, vp)
    };
    if let Some(l) = len {
        let phys = map_side(style.writing_mode, style.direction, inline_axis, start);
        *logical_slot(style, fam, phys) = l;
    }
}

/// The two-value `*-inline`/`*-block` shorthand: first value = start side,
/// second (or the first again) = end side.
fn set_logical_pair(
    style: &mut ComputedStyle,
    comps: &[Component],
    em: f32,
    rem: f32,
    vp: Viewport,
    fam: Fam,
    inline_axis: bool,
) {
    let Some(c0) = comps.first() else { return };
    let start_comps = std::slice::from_ref(c0);
    let end_comps = comps
        .get(1)
        .map(std::slice::from_ref)
        .unwrap_or(start_comps);
    set_logical(style, start_comps, em, rem, vp, fam, inline_axis, true);
    set_logical(style, end_comps, em, rem, vp, fam, inline_axis, false);
}

/// `inline-size`/`block-size` (+ min-/max-): map to physical width/height for
/// the writing-mode, then store.
fn set_logical_size(
    style: &mut ComputedStyle,
    comps: &[Component],
    em: f32,
    rem: f32,
    vp: Viewport,
    kind: SizeKind,
    inline_axis: bool,
) {
    // inline maps to width when the inline axis is horizontal (horizontal-tb).
    let to_width = inline_axis != style.writing_mode.is_vertical();
    // E107-M5: `max-*-size` takes `none` and rejects `auto`, like `max-width`.
    if let SizeKind::Max = kind {
        let slot = if to_width {
            &mut style.max_width
        } else {
            &mut style.max_height
        };
        return set_max_len(comps, em, rem, vp, slot);
    }
    let Some(l) = as_sizing(comps, em, rem, vp) else {
        return;
    };
    match kind {
        SizeKind::Main => {
            if to_width {
                style.width = l
            } else {
                style.height = l
            }
        }
        SizeKind::Min => {
            if to_width {
                style.min_width = l
            } else {
                style.min_height = l
            }
        }
        SizeKind::Max => {}
    }
}

/// E107-M5: the corner index (TL, TR, BR, BL) of a flow-relative corner
/// (`border-<block>-<inline>-radius`) in `style`'s writing mode and direction.
fn logical_corner(style: &ComputedStyle, block_start: bool, inline_start: bool) -> usize {
    let b = map_side(style.writing_mode, style.direction, false, block_start);
    let i = map_side(style.writing_mode, style.direction, true, inline_start);
    let top = matches!(b, Phys::Top) || matches!(i, Phys::Top);
    let left = matches!(b, Phys::Left) || matches!(i, Phys::Left);
    match (top, left) {
        (true, true) => 0,
        (true, false) => 1,
        (false, false) => 2,
        (false, true) => 3,
    }
}

/// E107-M5: the vertical `[px, %]` radii (`border_radius_v`, else the
/// horizontal ones).
fn radius_v(s: &ComputedStyle) -> [[f32; 4]; 2] {
    s.border_radius_v
        .as_deref()
        .copied()
        .unwrap_or([s.border_radius, s.border_radius_pct])
}

/// E107-M5: corner `i` ← horizontal `h` and vertical `v` `(px, %)` radii;
/// `border_radius_v` stays `None` while every corner is circular.
fn put_corner(s: &mut ComputedStyle, i: usize, h: (f32, f32), v: (f32, f32)) {
    let mut vv = radius_v(s);
    (s.border_radius[i], s.border_radius_pct[i]) = h;
    (vv[0][i], vv[1][i]) = v;
    s.border_radius_v = (vv != [s.border_radius, s.border_radius_pct]).then(|| Box::new(vv));
}

/// E107-M5: `border-*-radius: <h> [<v>]` (px or `%`, non-negative) on corner `i`.
fn set_corner_radius(
    style: &mut ComputedStyle,
    i: usize,
    comps: &[Component],
    em: f32,
    rem: f32,
    vp: Viewport,
) {
    let mut vals = Vec::with_capacity(2);
    for c in comps {
        let one = std::slice::from_ref(c);
        let r = match (as_px_with(one, em, rem, vp), single_percent(one)) {
            (Some(px), _) => (px, 0.0),
            (_, Some(p)) => (0.0, p),
            _ => return,
        };
        if r.0 < 0.0 || r.1 < 0.0 {
            return;
        }
        vals.push(r);
    }
    match vals[..] {
        [h] => put_corner(style, i, h, h),
        [h, v] => put_corner(style, i, h, v),
        _ => {}
    }
}

/// E107-M5: copy corner `i`'s radii from `src` (CSS-wide keywords).
fn copy_corner(dst: &mut ComputedStyle, src: &ComputedStyle, i: usize) {
    let sv = radius_v(src);
    let h = (src.border_radius[i], src.border_radius_pct[i]);
    put_corner(dst, i, h, (sv[0][i], sv[1][i]));
}

/// E107-M5: `flex-flow: <flex-direction> || <flex-wrap>`; an omitted part is
/// its initial value.
fn flex_flow_of(comps: &[Component]) -> Option<(FlexDirection, FlexWrap)> {
    if comps.is_empty() || comps.len() > 2 {
        return None;
    }
    let (mut dir, mut wrap) = (None, None);
    for c in comps {
        let one = std::slice::from_ref(c);
        match (flex_direction_of(one), flex_wrap_of(one)) {
            (Some(d), _) if dir.is_none() => dir = Some(d),
            (_, Some(w)) if wrap.is_none() => wrap = Some(w),
            _ => return None,
        }
    }
    Some((
        dir.unwrap_or(FlexDirection::Row),
        wrap.unwrap_or(FlexWrap::Nowrap),
    ))
}

// --- E32-M1: clip-path basic shapes ---

/// Map a `<geometry-box>` keyword to [`ClipGeometryBox`] (E70-M2).
fn clip_geometry_box(k: &str) -> Option<ClipGeometryBox> {
    match () {
        _ if k.eq_ignore_ascii_case("border-box") => Some(ClipGeometryBox::BorderBox),
        _ if k.eq_ignore_ascii_case("padding-box") => Some(ClipGeometryBox::PaddingBox),
        _ if k.eq_ignore_ascii_case("content-box") => Some(ClipGeometryBox::ContentBox),
        _ if k.eq_ignore_ascii_case("fill-box") => Some(ClipGeometryBox::FillBox),
        _ if k.eq_ignore_ascii_case("stroke-box") => Some(ClipGeometryBox::StrokeBox),
        _ if k.eq_ignore_ascii_case("view-box") => Some(ClipGeometryBox::ViewBox),
        _ if k.eq_ignore_ascii_case("margin-box") => Some(ClipGeometryBox::MarginBox),
        _ => None,
    }
}

/// E108-M9: whether `k`, a `<fill-rule>`, is `evenodd`.
fn fill_rule(k: &str) -> Option<bool> {
    match () {
        _ if k.eq_ignore_ascii_case("evenodd") => Some(true),
        _ if k.eq_ignore_ascii_case("nonzero") => Some(false),
        _ => None,
    }
}

/// `<clip-source> | <basic-shape> || <geometry-box>`
fn clip_path_value(comps: &[Component], u: grid::Units) -> Option<(Option<ClipShape>, Option<ClipGeometryBox>)> {
    // Split out a geometry-box keyword (any order); the remaining
    // components (the shape function) go to `parse_clip_path`.
    let mut gbox = None;
    let mut rest = comps.to_vec();
    rest.retain(|c| {
        let found = if let Component::Keyword(k) = c { clip_geometry_box(k) } else { None };
        gbox = found.or(gbox);
        found.is_none()
    });
    let shape = match &rest[..] {
        [Component::Function { name, raw_args }] if name.eq_ignore_ascii_case("url") => {
            Some(ClipShape::Url(strip_quotes(raw_args)))
        }
        _ => parse_clip_path(&rest, u),
    };
    (shape.is_some() || rest.is_empty() && gbox.is_some()).then_some((shape, gbox))
}

/// E212-M5: the value of a `clip-path` attribute in a file that has no styles.
// shortcut: an `em` is that of the initial font size.
pub fn clip_path_attribute(text: &str) -> Option<(Option<ClipShape>, Option<ClipGeometryBox>)> {
    let u = grid::Units { em: 16.0, rem: 16.0, vp: Viewport::from_width(0.0) };
    clip_path_value(&starfish_css::parse_component_values(text), u)
}

fn filled(shape: ClipShape, evenodd: Option<bool>) -> ClipShape {
    if evenodd == Some(true) { ClipShape::EvenOdd(Box::new(shape)) } else { shape }
}

/// E108-M9: `clip: rect(<top>, <right>, <bottom>, <left>)`, with or without the
/// commas.
fn clip_rect(raw_args: &str, u: grid::Units) -> Option<[Option<f32>; 4]> {
    let args = starfish_css::parse_component_values(raw_args);
    let sides: Vec<&[Component]> = match split_layers(&args)[..] {
        [all] => all.chunks(1).collect(),
        ref sides => sides.to_vec(),
    };
    let side = |c: &[Component]| match c {
        [Component::Keyword(k)] if k.eq_ignore_ascii_case("auto") => Some(None),
        c => as_px_with(c, u.em, u.rem, u.vp).map(Some),
    };
    sides.into_iter().map(side).collect::<Option<Vec<_>>>()?.try_into().ok()
}

/// A basic shape (CSS Shapes 1 §3).
fn parse_clip_path(comps: &[Component], u: grid::Units) -> Option<ClipShape> {
    let [Component::Function { name, raw_args }] = comps else {
        return None;
    };
    let args = starfish_css::parse_component_values(raw_args);
    let len = |c: &Component| comp_length_pct(c, u.em, u.rem, u.vp);
    let all = |g: &[Component]| g.iter().map(len).collect::<Option<Vec<_>>>();
    let split = |word: &str| {
        let at = args.iter().position(|c| matches!(c, Component::Keyword(k) if k.eq_ignore_ascii_case(word)));
        at.map_or((&args[..], None), |i| (&args[..i], Some(&args[i + 1..])))
    };
    let radius = |c: &Component| match c {
        Component::Keyword(k) if k.eq_ignore_ascii_case("closest-side") => Some(ClipRadius::ClosestSide),
        Component::Keyword(k) if k.eq_ignore_ascii_case("farthest-side") => Some(ClipRadius::FarthestSide),
        Component::Keyword(k) if k.eq_ignore_ascii_case("closest-corner") => Some(ClipRadius::ClosestCorner),
        Component::Keyword(k) if k.eq_ignore_ascii_case("farthest-corner") => Some(ClipRadius::FarthestCorner),
        c => len(c).map(ClipRadius::Length),
    };
    let center = |at: Option<&[Component]>| match at {
        Some(at) => parse_position(at, u.em, u.rem, u.vp),
        None => Some((LengthPct::Percent(50.0), LengthPct::Percent(50.0))),
    };
    let zero = LengthPct::Px(0.0);
    let inset = |[top, right, bottom, left]: [LengthPct; 4]| {
        let round = match split("round").1 {
            Some(r) => {
                let (px, pct, v) = border_radius_shorthand(r, u.em, u.rem, u.vp)?;
                Some(Box::new(Corners { px, pct, v }))
            }
            None => None,
        };
        Some(ClipShape::Inset { top, right, bottom, left, round })
    };
    // From the other side: what is left of 100% without these.
    let from_end = |used: &[LengthPct]| {
        let (px, pct) = used.iter().map(|l| l.parts()).fold((0.0, 0.0), |a, b| (a.0 + b.0, a.1 + b.1));
        LengthPct::Calc { px: -px, percent: 100.0 - pct }
    };
    match name.to_ascii_lowercase().as_str() {
        "inset" => inset(match all(split("round").0)?[..] {
            [a] => [a; 4],
            [a, b] => [a, b, a, b],
            [a, b, c] => [a, b, c, b],
            [a, b, c, d] => [a, b, c, d],
            _ => return None,
        }),
        "rect" => {
            let [t, r, b, l] = split("round").0 else { return None };
            let auto = |c: &Component| matches!(c, Component::Keyword(k) if k.eq_ignore_ascii_case("auto"));
            let near = |c| if auto(c) { Some(zero) } else { len(c) };
            let far = |c| if auto(c) { Some(zero) } else { len(c).map(|v| from_end(&[v])) };
            inset([near(t)?, far(r)?, far(b)?, near(l)?])
        }
        "xywh" => match all(split("round").0)?[..] {
            [x, y, w, h] => inset([y, from_end(&[x, w]), from_end(&[y, h]), x]),
            _ => None,
        },
        "circle" => {
            let (shape, at) = split("at");
            let (cx, cy) = center(at)?;
            let r = match shape {
                [] => ClipRadius::ClosestSide,
                [r] => radius(r)?,
                _ => return None,
            };
            Some(ClipShape::Circle { r, cx, cy })
        }
        "ellipse" => {
            let (shape, at) = split("at");
            let (cx, cy) = center(at)?;
            let (rx, ry) = match shape {
                [] => (ClipRadius::ClosestSide, ClipRadius::ClosestSide),
                [x, y] => (radius(x)?, radius(y)?),
                _ => return None,
            };
            Some(ClipShape::Ellipse { rx, ry, cx, cy })
        }
        "polygon" => {
            let mut groups = split_layers(&args);
            let evenodd = match groups.first() {
                Some([Component::Keyword(k)]) => Some(fill_rule(k)?),
                _ => None,
            };
            if evenodd.is_some() {
                groups.remove(0);
            }
            let point = |g: &&[Component]| match g {
                [x, y] => Some((len(x)?, len(y)?)),
                _ => None,
            };
            let points: Vec<_> = groups.iter().map(point).collect::<Option<_>>()?;
            (!points.is_empty()).then_some(filled(ClipShape::Polygon(points), evenodd))
        }
        "path" => {
            // `path([<fill-rule>,] <string>)`
            let (rule, data) = match raw_args.trim().split_once(',') {
                Some((k, rest)) if fill_rule(k.trim()).is_some() => (fill_rule(k.trim()), rest.trim()),
                _ => (None, raw_args.trim()),
            };
            let quoted = |q: char| data.strip_prefix(q).and_then(|t| t.strip_suffix(q));
            let data = quoted('"').or_else(|| quoted('\'')).unwrap_or(data);
            (!data.is_empty()).then(|| filled(ClipShape::Path(data.to_string()), rule))
        }
        "shape" => parse_shape(&args, u),
        _ => None,
    }
}

/// E138-M4: `shape(<fill-rule>? from <position>, <command>#)`.
fn parse_shape(args: &[Component], u: grid::Units) -> Option<ClipShape> {
    let len = |c: &Component| comp_length_pct(c, u.em, u.rem, u.vp);
    let word = |c: &Component| match c {
        Component::Keyword(k) => k.to_ascii_lowercase(),
        _ => String::new(),
    };
    let pair = |g: &[Component]| match g {
        [x, y] => Some((len(x)?, len(y)?)),
        _ => None,
    };
    let position = |g: &[Component]| parse_position(g, u.em, u.rem, u.vp);
    let zero = LengthPct::Px(0.0);
    let mut groups = split_layers(args).into_iter();
    let first = groups.next()?;
    let rule = first.first().and_then(|c| fill_rule(&word(c)));
    let [from, start @ ..] = &first[rule.is_some() as usize..] else { return None };
    if word(from) != "from" {
        return None;
    }
    let mut cmds = vec![ShapeCmd { kind: ShapeKind::Move, by: false, end: position(start)? }];
    for g in groups {
        let (name, rest) = g.split_first()?;
        if word(name) == "close" && rest.is_empty() {
            cmds.push(ShapeCmd { kind: ShapeKind::Close, by: false, end: (zero, zero) });
            continue;
        }
        let (how, rest) = rest.split_first()?;
        let by = match word(how).as_str() {
            "by" => true,
            "to" => false,
            _ => return None,
        };
        let point = |g: &[Component]| if by { pair(g) } else { position(g) };
        // One coordinate, or a side of the box.
        let along = |g: &[Component], sides: [&str; 2]| match g {
            [c] => len(c).or_else(|| match word(c).as_str() {
                _ if by => None,
                "center" => Some(LengthPct::Percent(50.0)),
                k => {
                    let i = sides.iter().position(|s| *s == k)?;
                    Some(LengthPct::Percent(i as f32 * 100.0))
                }
            }),
            _ => None,
        };
        let at = rest.iter().position(|c| matches!(word(c).as_str(), "with" | "of"));
        let (end, more) = at.map_or((rest, &rest[..0]), |i| (&rest[..i], &rest[i + 1..]));
        let control = |g: &[Component]| match g {
            [x, y, f, from] if word(f) == "from" => {
                let from = match word(from).as_str() {
                    "start" => ShapeFrom::Start,
                    "end" => ShapeFrom::End,
                    "origin" => ShapeFrom::Origin,
                    _ => return None,
                };
                Some(ShapeControl { at: (len(x)?, len(y)?), from })
            }
            g => {
                let from = if by { ShapeFrom::Start } else { ShapeFrom::Origin };
                Some(ShapeControl { at: point(g)?, from })
            }
        };
        let controls = |most: usize| {
            let list = more.split(|c| matches!(c, Component::Raw(r) if r == "/"));
            list.map(control).collect::<Option<Vec<_>>>().filter(|l| l.len() <= most)
        };
        let (kind, end) = match (word(name).as_str(), at.is_some()) {
            ("move", false) => (ShapeKind::Move, point(end)?),
            ("line", false) => (ShapeKind::Line, point(end)?),
            ("hline", false) => (ShapeKind::HLine, (along(end, ["left", "right"])?, zero)),
            ("vline", false) => (ShapeKind::VLine, (zero, along(end, ["top", "bottom"])?)),
            ("curve", true) => (ShapeKind::Curve(controls(2)?), point(end)?),
            ("smooth", false) => (ShapeKind::Smooth(Vec::new()), point(end)?),
            ("smooth", true) => (ShapeKind::Smooth(controls(1)?), point(end)?),
            ("arc", true) => {
                let rx = len(more.first()?)?;
                let ry = more.get(1).and_then(len);
                let (mut rotate, mut large, mut cw) = (0.0, false, false);
                let mut rest = more[1 + ry.is_some() as usize..].iter();
                while let Some(c) = rest.next() {
                    match word(c).as_str() {
                        "cw" => cw = true,
                        "ccw" => cw = false,
                        "large" => large = true,
                        "small" => large = false,
                        "rotate" => {
                            let Component::Dimension { value, unit } = rest.next()? else {
                                return None;
                            };
                            rotate = parse_angle_rad(&format!("{value}{unit}"))?.to_degrees();
                        }
                        _ => return None,
                    }
                }
                (ShapeKind::Arc { radii: (rx, ry), rotate, large, cw }, point(end)?)
            }
            _ => return None,
        };
        cmds.push(ShapeCmd { kind, by, end });
    }
    Some(filled(ClipShape::Shape(cmds), rule))
}

/// `contain` (E31-M1): `none`, `strict` (all but `inline-size`), `content` (that without
/// `size`) or any of `size`, `inline-size`, `layout`, `style` and `paint`.
fn apply_contain(style: &mut ComputedStyle, comps: &[Component]) {
    let has = |names: &[&str]| {
        comps.iter().any(|c| matches!(c, Component::Keyword(k) if names.iter().any(|n| k.eq_ignore_ascii_case(n))))
    };
    style.contain_size = has(&["size", "strict"]);
    style.contain_inline_size = has(&["inline-size"]); // E142-M5
    style.contain_layout = has(&["layout", "strict", "content"]);
    style.contain_paint = has(&["paint", "strict", "content"]);
    style.contain_style = has(&["style", "strict", "content"]); // E208-M2
}

/// E142-M3: the value of the break property `name`.
fn break_of(comps: &[Component], name: &str) -> Option<Break> {
    let [Component::Keyword(k)] = comps else { return None };
    let old = !name.starts_with("break");
    Some(match k.to_ascii_lowercase().as_str() {
        "auto" => Break::Auto,
        "avoid" => Break::Avoid,
        "avoid-column" if !old => Break::AvoidColumn,
        "avoid-page" if !old => Break::AvoidPage,
        "avoid-region" if !old => Break::AvoidRegion,
        _ if name.ends_with("inside") => return None,
        "always" if name.starts_with("page") => Break::Page,
        "always" if old => Break::Column,
        "left" if !name.starts_with('-') => Break::Left,
        "right" if !name.starts_with('-') => Break::Right,
        _ if old => return None,
        "always" => Break::Always,
        "all" => Break::All,
        "column" => Break::Column,
        "page" => Break::Page,
        "recto" => Break::Recto,
        "verso" => Break::Verso,
        "region" => Break::Region,
        _ => return None,
    })
}

fn text_orientation_of(comps: &[Component]) -> Option<TextOrientation> {
    match comps {
        [Component::Keyword(k)] => match k.to_ascii_lowercase().as_str() {
            "mixed" => Some(TextOrientation::Mixed),
            "upright" => Some(TextOrientation::Upright),
            "sideways" => Some(TextOrientation::Sideways),
            _ => None,
        },
        _ => None,
    }
}

fn unicode_bidi_of(comps: &[Component]) -> Option<UnicodeBidi> {
    match comps {
        [Component::Keyword(k)] => match k.to_ascii_lowercase().as_str() {
            "normal" => Some(UnicodeBidi::Normal),
            "embed" => Some(UnicodeBidi::Embed),
            "bidi-override" => Some(UnicodeBidi::BidiOverride),
            "isolate" => Some(UnicodeBidi::Isolate),
            "isolate-override" => Some(UnicodeBidi::IsolateOverride),
            "plaintext" => Some(UnicodeBidi::Plaintext),
            _ => None,
        },
        _ => None,
    }
}

/// `letter-spacing` / `word-spacing`: `<length>` (px/em/rem → px) or `normal` → 0.
/// E140-M8: a percentage is of the font size (CSS Text 4 §8.1, §8.2).
// shortcut: resolved here, so inherited as a length; keep a `LengthPct` when a
// page has a percentage on an ancestor in another font size.
fn spacing_of(comps: &[Component], em: f32, rem: f32, vp: Viewport) -> Option<f32> {
    match comps {
        [Component::Keyword(k)] if k.eq_ignore_ascii_case("normal") => Some(0.0),
        [c] => as_px_with(comps, em, rem, vp)
            .or_else(|| comp_length_pct(c, em, rem, vp).map(|l| l.resolve(em))),
        _ => None,
    }
}

/// E56-M2: `initial-letter: normal | <number> [<integer>]`. Returns the size
/// (lines tall) when a positive number leads; `normal` (or anything else) →
/// `None`. The optional sink integer is accepted but ignored (MVP).
fn initial_letter_of(comps: &[Component]) -> Option<f32> {
    match comps {
        [Component::Keyword(k)] if k.eq_ignore_ascii_case("normal") => None,
        [Component::Number(n), ..] if *n > 0.0 => Some(*n),
        _ => None,
    }
}

fn text_transform_of(comps: &[Component]) -> Option<TextTransform> {
    match comps {
        [Component::Keyword(k)] => match k.to_ascii_lowercase().as_str() {
            "none" => Some(TextTransform::None),
            "uppercase" => Some(TextTransform::Uppercase),
            "lowercase" => Some(TextTransform::Lowercase),
            "capitalize" => Some(TextTransform::Capitalize),
            _ => None,
        },
        _ => None,
    }
}

fn white_space_of(comps: &[Component]) -> Option<WhiteSpace> {
    match comps {
        [Component::Keyword(k)] => match k.to_ascii_lowercase().as_str() {
            "normal" => Some(WhiteSpace::Normal),
            "pre" => Some(WhiteSpace::Pre),
            "nowrap" => Some(WhiteSpace::Nowrap),
            "pre-wrap" => Some(WhiteSpace::PreWrap),
            "pre-line" => Some(WhiteSpace::PreLine),
            "break-spaces" => Some(WhiteSpace::BreakSpaces),
            _ => None,
        },
        _ => None,
    }
}

/// E200-M2: `<white-space-collapse> || <text-wrap-mode>`; the second: `nowrap`.
// shortcut: no `preserve-spaces` nor `discard`; `WhiteSpace` has no such value.
fn white_space_parts(comps: &[Component]) -> Option<(WhiteSpace, bool)> {
    let (mut collapse, mut nowrap) = (None, None);
    for c in comps {
        let Component::Keyword(k) = c else { return None };
        let twice = match k.to_ascii_lowercase().as_str() {
            "wrap" => nowrap.replace(false).is_some(),
            "nowrap" => nowrap.replace(true).is_some(),
            "collapse" => collapse.replace(WhiteSpace::Normal).is_some(),
            "preserve" => collapse.replace(WhiteSpace::PreWrap).is_some(),
            "preserve-breaks" => collapse.replace(WhiteSpace::PreLine).is_some(),
            "break-spaces" => collapse.replace(WhiteSpace::BreakSpaces).is_some(),
            _ => return None,
        };
        if twice {
            return None;
        }
    }
    let any = collapse.is_some() || nowrap.is_some();
    any.then(|| (collapse.unwrap_or(WhiteSpace::Normal), nowrap.unwrap_or(false)))
}

fn no_wrap(style: &ComputedStyle) -> bool {
    matches!(style.white_space, WhiteSpace::Nowrap | WhiteSpace::Pre) || style.text_wrap == TextWrap::Nowrap
}

/// E200-M2: `text-wrap-mode`, which is in `white_space` as in `text_wrap`.
fn set_wrap(style: &mut ComputedStyle, nowrap: bool) {
    style.white_space = match (style.white_space, nowrap) {
        (WhiteSpace::Normal, true) => WhiteSpace::Nowrap,
        (WhiteSpace::PreWrap, true) => WhiteSpace::Pre,
        (WhiteSpace::Nowrap, false) => WhiteSpace::Normal,
        (WhiteSpace::Pre, false) => WhiteSpace::PreWrap,
        (w, _) => w,
    };
    style.text_wrap = match (style.text_wrap, nowrap) {
        (_, true) => TextWrap::Nowrap,
        (TextWrap::Nowrap, false) => TextWrap::Wrap,
        (w, _) => w,
    };
}

fn word_break_of(comps: &[Component]) -> Option<WordBreak> {
    match comps {
        [Component::Keyword(k)] => match k.to_ascii_lowercase().as_str() {
            "normal" => Some(WordBreak::Normal),
            "break-all" => Some(WordBreak::BreakAll),
            "keep-all" => Some(WordBreak::KeepAll),
            "break-word" => Some(WordBreak::BreakWord),
            _ => None,
        },
        _ => None,
    }
}

fn overflow_wrap_of(comps: &[Component]) -> Option<OverflowWrap> {
    match comps {
        [Component::Keyword(k)] => match k.to_ascii_lowercase().as_str() {
            "normal" => Some(OverflowWrap::Normal),
            "break-word" => Some(OverflowWrap::BreakWord),
            "anywhere" => Some(OverflowWrap::Anywhere),
            _ => None,
        },
        _ => None,
    }
}

fn tab_size_of(comps: &[Component], em_basis: f32, rem: f32, vp: Viewport) -> Option<TabSize> {
    match comps {
        [Component::Number(n)] if *n >= 0.0 => Some(TabSize::Number(*n)),
        _ => as_length(comps, em_basis, rem, vp).and_then(|l| match in_range(l, comps) {
            Length::Px(v) if v >= 0.0 => Some(TabSize::Px(v)),
            _ => None,
        }),
    }
}

// E56-M3: `hanging-punctuation: none | [first] [last] [force-end | allow-end]`.
// MVP: returns whether the `first` keyword is present (other keywords parse but
// only `force-end`/`allow-end`/`last`/`none` are accepted, then ignored). Returns
// `None` for an unrecognised value so the declaration is left untouched.
fn hanging_punctuation_first_of(comps: &[Component]) -> Option<bool> {
    if let [Component::Keyword(k)] = comps {
        if k.eq_ignore_ascii_case("none") {
            return Some(false);
        }
    }
    let mut first = false;
    for c in comps {
        match c {
            Component::Keyword(k) => match k.to_ascii_lowercase().as_str() {
                "first" => first = true,
                "last" | "force-end" | "allow-end" => {}
                _ => return None,
            },
            _ => return None,
        }
    }
    Some(first)
}

// E56-M3: `text-wrap: wrap | nowrap | balance | pretty`.
fn text_wrap_of(comps: &[Component]) -> Option<TextWrap> {
    match comps {
        [Component::Keyword(k)] => match k.to_ascii_lowercase().as_str() {
            "wrap" => Some(TextWrap::Wrap),
            "nowrap" => Some(TextWrap::Nowrap),
            "balance" => Some(TextWrap::Balance),
            "pretty" => Some(TextWrap::Pretty),
            "auto" | "stable" => Some(TextWrap::Wrap), // E108-M6: the style alone
            _ => None,
        },
        _ => None,
    }
}

// E67-M3: `text-wrap-mode: wrap | nowrap`. Mode controls wrap on/off; folded
// into the single `text_wrap` enum, so `wrap` maps to plain Wrap (MVP).
fn text_wrap_mode_of(comps: &[Component]) -> Option<TextWrap> {
    match comps {
        [Component::Keyword(k)] => match k.to_ascii_lowercase().as_str() {
            "wrap" => Some(TextWrap::Wrap),
            "nowrap" => Some(TextWrap::Nowrap),
            _ => None,
        },
        _ => None,
    }
}

// E67-M3: `text-wrap-style: auto | balance | stable | pretty`. Assumes wrapping
// is on; `auto`/`stable` behave as plain Wrap (MVP).
fn text_wrap_style_of(comps: &[Component]) -> Option<TextWrap> {
    match comps {
        [Component::Keyword(k)] => match k.to_ascii_lowercase().as_str() {
            "auto" | "stable" => Some(TextWrap::Wrap),
            "balance" => Some(TextWrap::Balance),
            "pretty" => Some(TextWrap::Pretty),
            _ => None,
        },
        _ => None,
    }
}

// E67-M3: `text-wrap` shorthand. A single keyword routes through `text_wrap_of`
// (unchanged). Two keywords are a mode + a style (in either order); `nowrap` mode
// wins regardless of style, otherwise the style keyword resolves the enum.
fn text_wrap_shorthand_of(comps: &[Component]) -> Option<TextWrap> {
    match comps {
        [_] => text_wrap_of(comps),
        [a, b] => {
            let mut mode: Option<TextWrap> = None;
            let mut style: Option<TextWrap> = None;
            for c in [a, b] {
                if mode.is_none() {
                    if let Some(m) = text_wrap_mode_of(std::slice::from_ref(c)) {
                        mode = Some(m);
                        continue;
                    }
                }
                if style.is_none() {
                    if let Some(s) = text_wrap_style_of(std::slice::from_ref(c)) {
                        style = Some(s);
                    }
                }
            }
            match (mode, style) {
                (Some(TextWrap::Nowrap), _) => Some(TextWrap::Nowrap),
                (_, Some(s)) => Some(s),
                (Some(m), None) => Some(m),
                (None, None) => None,
            }
        }
        _ => None,
    }
}

fn hyphens_of(comps: &[Component]) -> Option<Hyphens> {
    match comps {
        [Component::Keyword(k)] => match k.to_ascii_lowercase().as_str() {
            "none" => Some(Hyphens::None),
            "manual" => Some(Hyphens::Manual),
            "auto" => Some(Hyphens::Auto),
            _ => None,
        },
        _ => None,
    }
}

fn font_family_of(comps: &[Component]) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur: Vec<String> = Vec::new();
    let flush = |cur: &mut Vec<String>, out: &mut Vec<String>| {
        if !cur.is_empty() {
            out.push(cur.join(" "));
            cur.clear();
        }
    };
    for c in comps {
        match c {
            Component::Comma => flush(&mut cur, &mut out),
            Component::Str(s) => cur.push(s.clone()),
            Component::Keyword(k) => cur.push(k.clone()),
            _ => {}
        }
    }
    flush(&mut cur, &mut out);
    out
}

/// E46-M1 `font-feature-settings: normal | <feature-tag-value>#`. Each
/// comma-separated entry is a quoted 4-char OpenType tag optionally followed by
/// an integer or `on`/`off` (default `on` = 1, `off` = 0; bare tag = 1). Tags
/// shorter than 4 chars are space-padded, longer truncated, matching the
/// `ttf-parser` `Tag` byte layout. `normal` (or empty) → `Some(empty)`. Returns
/// `None` only if nothing usable parsed, so an invalid declaration is ignored.
fn font_feature_settings_of(comps: &[Component]) -> Option<Vec<([u8; 4], u32)>> {
    // `normal` keyword → clear to no features.
    if let [Component::Keyword(k)] = comps {
        if k.eq_ignore_ascii_case("normal") {
            return Some(Vec::new());
        }
    }
    let mut out = Vec::new();
    // Split on commas into per-feature groups.
    for group in comps.split(|c| matches!(c, Component::Comma)) {
        let mut iter = group.iter().filter(|c| !matches!(c, Component::Raw(_)));
        let tag = match iter.next() {
            Some(Component::Str(s)) => s,
            _ => continue,
        };
        if tag.len() > 4 {
            continue;
        }
        let mut bytes = [b' '; 4];
        for (i, b) in tag.bytes().take(4).enumerate() {
            bytes[i] = b;
        }
        // Optional value: integer, or `on`/`off`. Absent → on (1).
        let value = match iter.next() {
            None => 1,
            Some(Component::Number(n)) if *n >= 0.0 => *n as u32,
            Some(Component::Keyword(k)) if k.eq_ignore_ascii_case("on") => 1,
            Some(Component::Keyword(k)) if k.eq_ignore_ascii_case("off") => 0,
            _ => continue,
        };
        out.push((bytes, value));
    }
    if out.is_empty() {
        None
    } else {
        Some(out)
    }
}

/// E46-M3 `font-variation-settings: normal | [<string> <number>]#`. Each group
/// is a 4-char axis tag (a quoted string) followed by a float coordinate, e.g.
/// `"wght" 700, "slnt" -10` → `[(b"wght", 700.0), (b"slnt", -10.0)]`. `normal`
/// → an empty list (cleared to `None` by the caller). Unlike feature values the
/// number is a signed float (axes like `slnt` use negatives).
fn font_variation_settings_of(comps: &[Component]) -> Option<Vec<([u8; 4], f32)>> {
    // `normal` keyword → clear to no variations.
    if let [Component::Keyword(k)] = comps {
        if k.eq_ignore_ascii_case("normal") {
            return Some(Vec::new());
        }
    }
    let mut out = Vec::new();
    // Split on commas into per-axis groups.
    for group in comps.split(|c| matches!(c, Component::Comma)) {
        let mut iter = group.iter().filter(|c| !matches!(c, Component::Raw(_)));
        let tag = match iter.next() {
            Some(Component::Str(s)) => s,
            _ => continue,
        };
        if tag.len() > 4 {
            continue;
        }
        let mut bytes = [b' '; 4];
        for (i, b) in tag.bytes().take(4).enumerate() {
            bytes[i] = b;
        }
        // Required value: a number (may be negative, e.g. `slnt -10`).
        let value = match iter.next() {
            Some(Component::Number(n)) => *n,
            _ => continue,
        };
        out.push((bytes, value));
    }
    if out.is_empty() {
        None
    } else {
        Some(out)
    }
}

/// E46-M2 `font-variant-caps`. MVP keywords; unknown → `None` (ignored).
fn font_variant_caps_of(comps: &[Component]) -> Option<FontVariantCaps> {
    match comps.first() {
        Some(Component::Keyword(k)) => match k.to_ascii_lowercase().as_str() {
            "normal" => Some(FontVariantCaps::Normal),
            "small-caps" => Some(FontVariantCaps::SmallCaps),
            "all-small-caps" => Some(FontVariantCaps::AllSmallCaps),
            "petite-caps" => Some(FontVariantCaps::PetiteCaps),
            "all-petite-caps" => Some(FontVariantCaps::AllPetiteCaps),
            "unicase" => Some(FontVariantCaps::Unicase),
            "titling-caps" => Some(FontVariantCaps::TitlingCaps),
            _ => None,
        },
        _ => None,
    }
}

/// E46-M2 `font-variant-ligatures`. MVP: a single keyword at a time.
fn font_variant_ligatures_of(comps: &[Component]) -> Option<FontVariantLigatures> {
    match comps.first() {
        Some(Component::Keyword(k)) => match k.to_ascii_lowercase().as_str() {
            "normal" => Some(FontVariantLigatures::Normal),
            "none" => Some(FontVariantLigatures::None),
            "common-ligatures" => Some(FontVariantLigatures::Common),
            "no-common-ligatures" => Some(FontVariantLigatures::NoCommon),
            "discretionary-ligatures" => Some(FontVariantLigatures::Discretionary),
            "no-discretionary-ligatures" => Some(FontVariantLigatures::NoDiscretionary),
            _ => None,
        },
        _ => None,
    }
}

/// E46-M2 `font-variant-numeric`. MVP: a single keyword at a time.
fn font_variant_numeric_of(comps: &[Component]) -> Option<FontVariantNumeric> {
    match comps.first() {
        Some(Component::Keyword(k)) => match k.to_ascii_lowercase().as_str() {
            "normal" => Some(FontVariantNumeric::Normal),
            "tabular-nums" => Some(FontVariantNumeric::Tabular),
            "proportional-nums" => Some(FontVariantNumeric::Proportional),
            "oldstyle-nums" => Some(FontVariantNumeric::Oldstyle),
            "lining-nums" => Some(FontVariantNumeric::Lining),
            _ => None,
        },
        _ => None,
    }
}

/// E140-M2: `font-variant-east-asian`: `normal`, or some of `EAST_ASIAN`.
fn font_variant_east_asian_of(comps: &[Component]) -> Option<u16> {
    let mut set = 0;
    for c in comps {
        let Component::Keyword(k) = c else { return None };
        if comps.len() == 1 && k.eq_ignore_ascii_case("normal") {
            return Some(0);
        }
        let i = EAST_ASIAN.iter().position(|e| k.eq_ignore_ascii_case(e.0))?;
        let group = match i {
            0..6 => 0b11_1111,
            6..8 => 0b1100_0000,
            _ => 1 << i,
        };
        if set & group != 0 {
            return None;
        }
        set |= 1 << i;
    }
    Some(set)
}

/// E46-M2 `font-variant` shorthand (MVP). `normal` resets all variant longhands;
/// otherwise each recognized keyword sets the matching longhand. Resets to
/// `normal` first so e.g. `font-variant: small-caps` clears a prior numeric.
fn apply_font_variant_shorthand(style: &mut ComputedStyle, comps: &[Component]) {
    // A single `normal` resets everything.
    if let [Component::Keyword(k)] = comps {
        if k.eq_ignore_ascii_case("normal") {
            style.font_variant_caps = FontVariantCaps::Normal;
            style.font_variant_ligatures = FontVariantLigatures::Normal;
            style.font_variant_numeric = FontVariantNumeric::Normal;
            style.font_variant_east_asian = 0;
            return;
        }
    }
    let mut any = false;
    let mut caps = FontVariantCaps::Normal;
    let mut ligs = FontVariantLigatures::Normal;
    let mut nums = FontVariantNumeric::Normal;
    let mut east_asian = 0;
    for c in comps {
        let Component::Keyword(_) = c else { continue };
        if let Some(v) = font_variant_caps_of(std::slice::from_ref(c)) {
            if v != FontVariantCaps::Normal {
                caps = v;
                any = true;
                continue;
            }
        }
        if let Some(v) = font_variant_ligatures_of(std::slice::from_ref(c)) {
            if v != FontVariantLigatures::Normal {
                ligs = v;
                any = true;
                continue;
            }
        }
        if let Some(v) = font_variant_numeric_of(std::slice::from_ref(c)) {
            if v != FontVariantNumeric::Normal {
                nums = v;
                any = true;
                continue;
            }
        }
        if let Some(v) = font_variant_east_asian_of(std::slice::from_ref(c)) {
            east_asian |= v;
            any |= v != 0;
        }
        // unrecognized keyword ignored
    }
    if any {
        style.font_variant_caps = caps;
        style.font_variant_ligatures = ligs;
        style.font_variant_numeric = nums;
        style.font_variant_east_asian = east_asian;
    }
}

// --- shorthands ---

/// 1–4 lengths → [top, right, bottom, left]. `no_auto` coerces `auto`→`Px(0)`.
/// Each component must parse on its own; otherwise the whole shorthand is None.
fn shorthand_lengths(
    comps: &[Component],
    em_basis: f32,
    rem: f32,
    vp: Viewport,
    no_auto: bool,
) -> Option<[Length; 4]> {
    let mut vals = Vec::with_capacity(4);
    for c in comps {
        let slice = std::slice::from_ref(c);
        let l = if no_auto {
            as_length_no_auto(slice, em_basis, rem, vp)
        } else {
            as_length(slice, em_basis, rem, vp)
        };
        vals.push(l?);
    }
    expand4(&vals)
}

fn shorthand_px(comps: &[Component], em_basis: f32, rem: f32, vp: Viewport) -> Option<[f32; 4]> {
    let mut vals = Vec::with_capacity(4);
    for c in comps {
        let slice = std::slice::from_ref(c);
        let px = as_px_with(slice, em_basis, rem, vp).or_else(|| border_width_keyword(slice))?;
        vals.push(px);
    }
    expand4(&vals)
}

/// E60-M2: one component → a `scroll-padding` value. `auto` ⇒ 0; otherwise a
/// `<length-percentage>` (`%` kept for snap-time resolution; em/rem folded now).
fn scroll_pad_value(c: &Component, em: f32, rem: f32, vp: Viewport) -> Option<LengthPct> {
    if let Component::Keyword(k) = c {
        if k.eq_ignore_ascii_case("auto") {
            return Some(LengthPct::Px(0.0));
        }
    }
    comp_length_pct(c, em, rem, vp)
}

/// E60-M2: `scroll-padding` shorthand → 1–4 values expanded to the four sides.
fn scroll_pad_shorthand(
    comps: &[Component],
    em: f32,
    rem: f32,
    vp: Viewport,
) -> Option<[LengthPct; 4]> {
    let mut vals = Vec::with_capacity(4);
    for c in comps {
        vals.push(scroll_pad_value(c, em, rem, vp)?);
    }
    expand4(&vals)
}

/// E226-M1: of a logical `scroll-margin-*` or `scroll-padding-*`: whether it is the margin,
/// of the inline axis, and which ends (the start?).
fn scroll_side(name: &str) -> Option<(bool, bool, &'static [bool])> {
    let (margin, rest) = match name.strip_prefix("scroll-margin-") {
        Some(rest) => (true, rest),
        None => (false, name.strip_prefix("scroll-padding-")?),
    };
    Some(match rest {
        "block" => (margin, false, &[true, false]),
        "inline" => (margin, true, &[true, false]),
        "block-start" => (margin, false, &[true]),
        "block-end" => (margin, false, &[false]),
        "inline-start" => (margin, true, &[true]),
        "inline-end" => (margin, true, &[false]),
        _ => return None,
    })
}

/// E60-M2: write one `scroll-padding-<side>` longhand into the boxed inset.
fn set_scroll_pad(
    comps: &[Component],
    em: f32,
    rem: f32,
    vp: Viewport,
    style: &mut ComputedStyle,
    side: usize,
) {
    if comps.len() == 1 {
        if let Some(v) = scroll_pad_value(&comps[0], em, rem, vp) {
            style.scroll_inset.get_or_insert_with(Default::default).padding[side] = v;
        }
    }
}

/// E60-M2: write one `scroll-margin-<side>` longhand (px) into the boxed inset.
fn set_scroll_margin(
    comps: &[Component],
    em: f32,
    rem: f32,
    vp: Viewport,
    style: &mut ComputedStyle,
    side: usize,
) {
    if let Some(px) = as_px_with(comps, em, rem, vp) {
        style.scroll_inset.get_or_insert_with(Default::default).margin[side] = px;
    }
}

/// CSS 1–4 value expansion to [top, right, bottom, left].
fn expand4<T: Clone>(vals: &[T]) -> Option<[T; 4]> {
    match vals {
        [a] => Some([a.clone(), a.clone(), a.clone(), a.clone()]),
        [v, h] => Some([v.clone(), h.clone(), v.clone(), h.clone()]),
        [t, h, b] => Some([t.clone(), h.clone(), b.clone(), h.clone()]),
        [t, r, b, l] => Some([t.clone(), r.clone(), b.clone(), l.clone()]),
        _ => None,
    }
}

/// E87-M2: the physical sides (0 top, 1 right, 2 bottom, 3 left) a
/// `border[-side][-width|-style|-color]` property sets, in value order, and its
/// part (`""` for the `<width> || <style> || <color>` shorthand). Flow-relative
/// sides map through `style`'s writing mode and direction. `None` for any other
/// name (`border-radius`, `border-image-width`, …).
pub(crate) fn border_sides<'a>(
    style: &ComputedStyle,
    name: &'a str,
) -> Option<(Vec<usize>, &'a str)> {
    let rest = name.strip_prefix("border")?;
    let (rest, part) = match rest.rsplit_once('-') {
        Some((r, p @ ("width" | "style" | "color"))) => (r, p),
        _ => (rest, ""),
    };
    let flow =
        |inline, start| map_side(style.writing_mode, style.direction, inline, start) as usize;
    let sides = match rest {
        "" => vec![0, 1, 2, 3],
        "-top" => vec![0],
        "-right" => vec![1],
        "-bottom" => vec![2],
        "-left" => vec![3],
        "-block" => vec![flow(false, true), flow(false, false)],
        "-inline" => vec![flow(true, true), flow(true, false)],
        "-block-start" => vec![flow(false, true)],
        "-block-end" => vec![flow(false, false)],
        "-inline-start" => vec![flow(true, true)],
        "-inline-end" => vec![flow(true, false)],
        _ => return None,
    };
    Some((sides, part))
}

/// E87-M2: apply a `border*` property to `sides`. A `-width` / `-style` /
/// `-color` property takes one value per side (1–4 for all four, start [end] for
/// two); the shorthand takes `<width> || <style> || <color>` in any order for
/// every side, an omitted part reset (width `medium`, style `none`, color
/// currentColor — the cascade resets that). Returns `true` if a color was set.
fn apply_border(
    style: &mut ComputedStyle,
    sides: &[usize],
    part: &str,
    comps: &[Component],
    em_basis: f32,
    rem: f32,
    vp: Viewport,
) -> bool {
    let width = |c: &Component| {
        let one = std::slice::from_ref(c);
        as_px_with(one, em_basis, rem, vp).or_else(|| border_width_keyword(one))
    };
    let line_style = |c: &Component| match c {
        Component::Keyword(k) if is_style_keyword(k) => Some(style_keyword(k)),
        _ => None,
    };
    let color = |c: &Component| as_color(std::slice::from_ref(c));
    let n = sides.len();
    match part {
        "width" => {
            for (&i, w) in sides
                .iter()
                .zip(per_side(comps, n, width).unwrap_or_default())
            {
                *border_width_mut(style, i) = w;
            }
        }
        "style" => {
            for (&i, s) in sides
                .iter()
                .zip(per_side(comps, n, line_style).unwrap_or_default())
            {
                style.border_style[i] = s;
            }
        }
        "color" => {
            let colors = per_side(comps, n, color).unwrap_or_default();
            for (&i, &c) in sides.iter().zip(&colors) {
                style.border_color[i] = c;
                style.border_current[i] = false; // E139-M8
            }
            return !colors.is_empty();
        }
        _ => {
            let (mut w, mut s, mut col) = (3.0, BorderStyle::None, None);
            for c in comps {
                if let Some(v) = width(c) {
                    w = v;
                } else if let Some(v) = line_style(c) {
                    s = v;
                } else if let Some(v) = color(c) {
                    col = Some(v);
                }
            }
            for &i in sides {
                *border_width_mut(style, i) = w;
                style.border_style[i] = s;
                if let Some(c) = col {
                    style.border_color[i] = c;
                    style.border_current[i] = false; // E139-M8
                }
            }
            return col.is_some();
        }
    }
    false
}

/// Spread the values of `comps` over `n` sides: four sides take the CSS 1–4
/// value expansion, two take start [end], one takes one value. `None` if a
/// value doesn't parse or the count doesn't fit.
fn per_side<T: Clone>(
    comps: &[Component],
    n: usize,
    parse: impl Fn(&Component) -> Option<T>,
) -> Option<Vec<T>> {
    let vals: Vec<T> = comps.iter().map(parse).collect::<Option<_>>()?;
    match (n, vals.len()) {
        (4, _) => expand4(&vals).map(Vec::from),
        (2, 1 | 2) => Some(vec![vals[0].clone(), vals[vals.len() - 1].clone()]),
        (1, 1) => Some(vals),
        _ => None,
    }
}

/// The border-width field of physical side `i` (0 top, 1 right, 2 bottom, 3 left).
pub(crate) fn border_width_mut(style: &mut ComputedStyle, i: usize) -> &mut f32 {
    match i {
        0 => &mut style.border_top_width,
        1 => &mut style.border_right_width,
        2 => &mut style.border_bottom_width,
        _ => &mut style.border_left_width,
    }
}

/// `outline: <width> || <style> || <color>` in any order (E16-M3). Mirrors
/// the `border` shorthand (`apply_border`) but writes into `style.outline`.
/// `outline-offset` is NOT part of this shorthand (it has its own longhand).
fn apply_outline_shorthand(
    style: &mut ComputedStyle,
    comps: &[Component],
    em_basis: f32,
    rem: f32,
    vp: Viewport,
) {
    style.outline.color = style.color;
    for c in comps {
        match c {
            Component::Dimension { .. } | Component::Number(_) => {
                if let Some(px) = as_px_with(std::slice::from_ref(c), em_basis, rem, vp) {
                    style.outline.width = px;
                }
            }
            Component::Color(rgba) => style.outline.color = *rgba,
            Component::Keyword(k) if k.eq_ignore_ascii_case("transparent") => {
                style.outline.color = TRANSPARENT;
            }
            // `auto` outline-style → Solid.
            Component::Keyword(k) if k.eq_ignore_ascii_case("auto") => {
                style.outline.style = BorderStyle::Solid;
                style.outline.auto = true; // E116-M3
            }
            Component::Keyword(k) if is_style_keyword(k) && !k.eq_ignore_ascii_case("hidden") => {
                style.outline.style = style_keyword(k);
                style.outline.auto = false; // E116-M3
            }
            Component::Keyword(_) => {
                if let Some(px) = border_width_keyword(std::slice::from_ref(c)) {
                    style.outline.width = px;
                }
            }
            _ => {}
        }
    }
}

// --- M1: text-decoration / list-style ---

/// Parse `none | [underline || overline || line-through]`. For the
/// `text-decoration` shorthand we ignore any color/style components (M1 always
/// uses the text color + solid). Returns None if no line keyword present.
fn text_decoration_of(comps: &[Component]) -> Option<TextDecorationLine> {
    let mut line = TextDecorationLine::NONE;
    let mut saw_keyword = false;
    for c in comps {
        if let Component::Keyword(k) = c {
            match k.to_ascii_lowercase().as_str() {
                "underline" => {
                    line.insert(TextDecorationLine::UNDERLINE);
                    saw_keyword = true;
                }
                "overline" => {
                    line.insert(TextDecorationLine::OVERLINE);
                    saw_keyword = true;
                }
                "line-through" => {
                    line.insert(TextDecorationLine::LINE_THROUGH);
                    saw_keyword = true;
                }
                "none" => saw_keyword = true, // explicit none → NONE
                _ => {}                       // solid/color/etc. in the shorthand → ignored
            }
        }
    }
    if saw_keyword {
        Some(line)
    } else {
        None
    }
}

/// E41-M1: a `text-decoration-style` keyword anywhere in the list.
fn text_decoration_style_of(comps: &[Component]) -> Option<TextDecorationStyle> {
    for c in comps {
        if let Component::Keyword(k) = c {
            match k.to_ascii_lowercase().as_str() {
                "solid" => return Some(TextDecorationStyle::Solid),
                "double" => return Some(TextDecorationStyle::Double),
                "dotted" => return Some(TextDecorationStyle::Dotted),
                "dashed" => return Some(TextDecorationStyle::Dashed),
                "wavy" => return Some(TextDecorationStyle::Wavy),
                _ => {}
            }
        }
    }
    None
}

/// E41-M2: `text-decoration-thickness: auto | <length> | <percentage>` (of the
/// font size): `auto` is `Some(None)`.
// shortcut: `from-font` is `auto`; the font's own when a page needs it.
fn text_decoration_thickness_of(
    comps: &[Component],
    em: f32,
    rem: f32,
    vp: Viewport,
) -> Option<Option<f32>> {
    if let [Component::Keyword(k)] = comps {
        if k.eq_ignore_ascii_case("auto") || k.eq_ignore_ascii_case("from-font") {
            return Some(None);
        }
    }
    text_line_length(comps, em, rem, vp).map(Some)
}

/// E41-M2: `text-underline-offset: auto | <length> | <percentage>`, as above.
fn text_underline_offset_of(comps: &[Component], em: f32, rem: f32, vp: Viewport) -> Option<Option<f32>> {
    if let [Component::Keyword(k)] = comps {
        if k.eq_ignore_ascii_case("auto") {
            return Some(None);
        }
    }
    text_line_length(comps, em, rem, vp).map(Some)
}

fn text_line_length(comps: &[Component], em: f32, rem: f32, vp: Viewport) -> Option<f32> {
    // E134-M3: also a `calc()` with a percentage.
    match comps {
        [c] => comp_length_pct(c, em, rem, vp).map(|l| l.resolve(em)),
        _ => None,
    }
}

/// E41-M3: `text-emphasis-style: none | [filled|open] || <shape> | <string>`.
/// A quoted string → `EmphasisShape::Str`. Otherwise `filled`/`open` set the
/// fill (default `filled`) and a shape keyword sets the shape (default `Auto`).
/// `none` (or nothing recognizable) → `None`.
fn text_emphasis_style_of(comps: &[Component]) -> Option<EmphasisMark> {
    // A quoted string is its own value (ignores fill/shape keywords).
    for c in comps {
        if let Component::Str(s) = c {
            return Some(EmphasisMark {
                filled: true,
                shape: EmphasisShape::Str(s.clone()),
            });
        }
    }
    let mut filled = true;
    let mut shape: Option<EmphasisShape> = None;
    let mut saw_keyword = false;
    for c in comps {
        if let Component::Keyword(k) = c {
            match k.to_ascii_lowercase().as_str() {
                "none" => {} // `none` (no fill/shape keyword) → None below
                "filled" => {
                    filled = true;
                    saw_keyword = true;
                }
                "open" => {
                    filled = false;
                    saw_keyword = true;
                }
                "dot" => {
                    shape = Some(EmphasisShape::Dot);
                    saw_keyword = true;
                }
                "circle" => {
                    shape = Some(EmphasisShape::Circle);
                    saw_keyword = true;
                }
                "double-circle" => {
                    shape = Some(EmphasisShape::DoubleCircle);
                    saw_keyword = true;
                }
                "triangle" => {
                    shape = Some(EmphasisShape::Triangle);
                    saw_keyword = true;
                }
                "sesame" => {
                    shape = Some(EmphasisShape::Sesame);
                    saw_keyword = true;
                }
                _ => {}
            }
        }
    }
    if !saw_keyword {
        return None;
    }
    Some(EmphasisMark {
        filled,
        shape: shape.unwrap_or(EmphasisShape::Auto),
    })
}

/// E41-M3: `text-emphasis-position`. Returns `Some(true)` for `over`,
/// `Some(false)` for `under`, `None` if neither keyword present.
fn text_emphasis_position_of(comps: &[Component]) -> Option<bool> {
    for c in comps {
        if let Component::Keyword(k) = c {
            match k.to_ascii_lowercase().as_str() {
                "over" => return Some(true),
                "under" => return Some(false),
                _ => {}
            }
        }
    }
    None
}

fn list_style_position_of(k: &str) -> Option<ListStylePosition> {
    match k.to_ascii_lowercase().as_str() {
        "inside" => Some(ListStylePosition::Inside),
        "outside" => Some(ListStylePosition::Outside),
        _ => None,
    }
}

fn list_style_type_of(comps: &[Component]) -> Option<ListStyleType> {
    match comps {
        [Component::Keyword(k)] => match k.to_ascii_lowercase().as_str() {
            "disc" => Some(ListStyleType::Disc),
            "circle" => Some(ListStyleType::Circle),
            "square" => Some(ListStyleType::Square),
            "disclosure-closed" => Some(ListStyleType::DisclosureClosed),
            "disclosure-open" => Some(ListStyleType::DisclosureOpen),
            "none" => Some(ListStyleType::None),
            k => crate::CounterStyleKind::numbering(k).map(ListStyleType::Counter),
        },
        _ => None,
    }
}

/// E53-M1: parse a `list-style-image` value. `url(...)` → `Some(Some(url))`;
/// `none` → `Some(None)`; anything else → `None` (declaration leaves it
/// unchanged). The outer `Option` reports whether a recognized value was seen.
fn list_style_image_of(comps: &[Component]) -> Option<Option<Box<str>>> {
    match comps {
        [Component::Keyword(k)] if k.eq_ignore_ascii_case("none") => Some(None),
        _ => list_style_image_url(comps).map(|u| Some(u.into_boxed_str())),
    }
}

/// E53-M1: the first `url(...)` argument among `comps`, if any (shared by the
/// `list-style-image` property and the `list-style` shorthand).
fn list_style_image_url(comps: &[Component]) -> Option<String> {
    comps.iter().find_map(image_url)
}

/// E68-M1: get a mutable `BorderImage`, creating a default (empty source) one
/// if absent. Lets the `border-image-source`/`border-image-slice` longhands
/// build up the single boxed value independently.
fn border_image_mut(style: &mut ComputedStyle) -> &mut BorderImage {
    style
        .border_image
        .get_or_insert_with(|| Box::new(BorderImage::default()))
}

/// E69-M1: lazily create the boxed `OffsetPath` so `offset-path` and
/// `offset-distance` build one shared `Option<Box<OffsetPath>>`.
fn offset_mut(style: &mut ComputedStyle) -> &mut OffsetPath {
    style
        .offset
        .get_or_insert_with(|| Box::new(OffsetPath::default()))
}

/// E71-M1: lazily create the boxed `AnchorData` so `anchor-name`,
/// `position-anchor`, and the `anchor()` insets all build one shared
/// `Option<Box<AnchorData>>`.
fn anchor_mut(style: &mut ComputedStyle) -> &mut AnchorData {
    style
        .anchor
        .get_or_insert_with(|| Box::new(AnchorData::default()))
}

/// E71-M2: parse `position-area: <1-2 keywords>` into row/col bands. Rows
/// `top→Start, center→Center, bottom→End`; cols `left→Start, center→Center,
/// right→End`; logical `start→Start, end→End`. One physical keyword sets only
/// its axis (the other defaults to `Center`); `center` ⇒ both `Center`. Returns
/// `None` if no keyword maps. `span-*` / unknown keywords are ignored.
fn parse_position_area(comps: &[Component]) -> Option<PositionArea> {
    // Classified keyword: which axis it pins, and to which band.
    enum K {
        Row(AreaBand),
        Col(AreaBand),
        Both(AreaBand), // center / logical start|end (ambiguous axis)
    }
    let classify = |k: &str| -> Option<K> {
        match k.to_ascii_lowercase().as_str() {
            "top" => Some(K::Row(AreaBand::Start)),
            "bottom" => Some(K::Row(AreaBand::End)),
            "left" => Some(K::Col(AreaBand::Start)),
            "right" => Some(K::Col(AreaBand::End)),
            "center" => Some(K::Both(AreaBand::Center)),
            "start" | "self-start" => Some(K::Both(AreaBand::Start)),
            "end" | "self-end" => Some(K::Both(AreaBand::End)),
            _ => None,
        }
    };
    let mut row: Option<AreaBand> = None;
    let mut col: Option<AreaBand> = None;
    let mut both: Vec<AreaBand> = Vec::new();
    let mut any = false;
    for c in comps {
        let Component::Keyword(k) = c else { continue };
        match classify(k) {
            Some(K::Row(b)) => {
                row = Some(b);
                any = true;
            }
            Some(K::Col(b)) => {
                col = Some(b);
                any = true;
            }
            Some(K::Both(b)) => {
                both.push(b);
                any = true;
            }
            None => {}
        }
    }
    if !any {
        return None;
    }
    // Assign ambiguous (logical/center) keywords to whichever axis is still
    // free: first to row, then to col (block-then-inline order).
    for b in both {
        if row.is_none() {
            row = Some(b);
        } else if col.is_none() {
            col = Some(b);
        }
    }
    Some(PositionArea {
        row: row.unwrap_or(AreaBand::Center),
        col: col.unwrap_or(AreaBand::Center),
    })
}

/// E71-M1: parse a single dashed-ident (`--x`) from a component slice. Returns
/// `None` for `none`/anything else. Used by `anchor-name`/`position-anchor`.
fn parse_dashed_ident(comps: &[Component]) -> Option<String> {
    match comps {
        [Component::Keyword(k)] if k.starts_with("--") => Some(k.clone()),
        _ => None,
    }
}

/// E71-M1: parse an `anchor(<name>? <side>)` inset value. The raw_args are
/// whitespace-split: an optional leading `--name` dashed-ident, then a side
/// keyword or a `<percentage>`. Returns `None` if no valid side was found.
fn parse_anchor_side(raw_args: &str) -> Option<AnchorSide> {
    let mut toks = raw_args.split_whitespace();
    let mut first = toks.next()?;
    let mut anchor = None;
    if first.starts_with("--") {
        anchor = Some(first.to_string());
        first = toks.next()?;
    }
    let side = match first.to_ascii_lowercase().as_str() {
        "top" => AnchorSideKw::Top,
        "right" => AnchorSideKw::Right,
        "bottom" => AnchorSideKw::Bottom,
        "left" => AnchorSideKw::Left,
        "center" => AnchorSideKw::Center,
        "start" => AnchorSideKw::Start,
        "end" => AnchorSideKw::End,
        s if s.ends_with('%') => AnchorSideKw::Percent(s.trim_end_matches('%').parse().ok()?),
        _ => return None,
    };
    Some(AnchorSide { anchor, side })
}

/// E71-M3: parse an `anchor-size(<name>? <dim>?)` value. `raw_args` is
/// whitespace-split: an optional leading `--name`, then an optional dimension
/// keyword. `default_dim` is used when the dim is omitted (`Width` for the
/// `width` property, `Height` for `height`). Returns `None` if a non-name,
/// non-dim token is present.
fn parse_anchor_size(raw_args: &str, default_dim: AnchorDim) -> Option<AnchorSizeRef> {
    let mut anchor = None;
    let mut dim = None;
    for tok in raw_args.split_whitespace() {
        if tok.starts_with("--") {
            anchor = Some(tok.to_string());
            continue;
        }
        let d = match tok.to_ascii_lowercase().as_str() {
            "width" => AnchorDim::Width,
            "height" => AnchorDim::Height,
            "block" => AnchorDim::Block,
            "inline" => AnchorDim::Inline,
            "self-block" => AnchorDim::SelfBlock,
            "self-inline" => AnchorDim::SelfInline,
            _ => return None,
        };
        dim = Some(d);
    }
    Some(AnchorSizeRef {
        anchor,
        dim: dim.unwrap_or(default_dim),
    })
}

/// E71-M3: handle a `width`/`height` value that may be an `anchor-size()`
/// function. `is_height` selects the field and the default dimension. When an
/// `anchor-size()` is found, store the `AnchorSizeRef` and leave the `Length` as
/// `Auto`; otherwise parse the `Length` as usual AND clear the stored ref (so a
/// later non-anchor value overrides).
fn set_size(
    comps: &[Component],
    em_basis: f32,
    rem: f32,
    vp: Viewport,
    style: &mut ComputedStyle,
    is_height: bool,
) {
    if let [Component::Function { name, raw_args }] = comps {
        if name.eq_ignore_ascii_case("anchor-size") {
            let default_dim = if is_height {
                AnchorDim::Height
            } else {
                AnchorDim::Width
            };
            if let Some(r) = parse_anchor_size(raw_args, default_dim) {
                let a = anchor_mut(style);
                if is_height {
                    a.size_h = Some(r);
                    style.height = Length::Auto;
                } else {
                    a.size_w = Some(r);
                    style.width = Length::Auto;
                }
                return;
            }
        }
    }
    let slot = if is_height {
        &mut style.height
    } else {
        &mut style.width
    };
    set_sizing(comps, em_basis, rem, vp, slot);
    if let Some(a) = style.anchor.as_mut() {
        if is_height {
            a.size_h = None;
        } else {
            a.size_w = None;
        }
    }
}

/// E71-M1: handle a `top`/`right`/`bottom`/`left` inset whose value may be an
/// `anchor()` function. `idx` is the side index (top=0,right=1,bottom=2,left=3)
/// and `len` is the target `Length` field. If an `anchor()` is found, store the
/// `AnchorSide` and leave the `Length` as `Auto`; otherwise parse the `Length`
/// as usual AND clear `sides[idx]` (so a later non-anchor value overrides).
fn set_inset(
    comps: &[Component],
    em_basis: f32,
    rem: f32,
    vp: Viewport,
    style: &mut ComputedStyle,
    idx: usize,
) {
    if let [Component::Function { name, raw_args }] = comps {
        if name.eq_ignore_ascii_case("anchor") {
            if let Some(side) = parse_anchor_side(raw_args) {
                anchor_mut(style).sides[idx] = Some(side);
                let len = match idx {
                    0 => &mut style.top,
                    1 => &mut style.right,
                    2 => &mut style.bottom,
                    _ => &mut style.left,
                };
                *len = Length::Auto;
                return;
            }
        }
    }
    let len = match idx {
        0 => &mut style.top,
        1 => &mut style.right,
        2 => &mut style.bottom,
        _ => &mut style.left,
    };
    set_len(comps, em_basis, rem, vp, len);
    if let Some(a) = style.anchor.as_mut() {
        a.sides[idx] = None;
    }
}

/// E69-M1/M3: parse an `<offset-path>` value: `none` | `path(...)` |
/// `ray(<angle>)` | `circle()/ellipse()/inset()/polygon()`. Returns `None` if
/// nothing matched (so a malformed value leaves the current value untouched).
fn parse_offset_path_value(comps: &[Component], u: grid::Units) -> Option<OffsetPathValue> {
    match comps {
        [Component::Keyword(k)] if k.eq_ignore_ascii_case("none") => Some(OffsetPathValue::None),
        [Component::Function { name, raw_args }] if name.eq_ignore_ascii_case("path") => {
            Some(OffsetPathValue::Path(strip_quotes(raw_args)))
        }
        // `ray(<angle> [size]? [contain]? [at <position>]?)` — MVP: take the first
        // angle token, ignore the rest.
        [Component::Function { name, raw_args }] if name.eq_ignore_ascii_case("ray") => {
            let angle = raw_args.split_whitespace().find_map(parse_angle_rad)?;
            Some(OffsetPathValue::Ray { angle })
        }
        // basic shapes reuse the clip-path parser.
        _ => parse_clip_path(comps, u).map(OffsetPathValue::Shape),
    }
}

/// E69-M3: the `offset` shorthand. Splits on `/` (before = path/distance/rotate,
/// after = anchor); resets unspecified longhands to initial.
fn apply_offset_shorthand(
    style: &mut ComputedStyle,
    comps: &[Component],
    em: f32,
    rem: f32,
    vp: Viewport,
) {
    use std::f32::consts::PI;
    let u = grid::Units { em, rem, vp };
    let mut sides = comps.split(|c| matches!(c, Component::Raw(s) if s == "/"));
    let before = sides.next().unwrap_or(&[]);
    let after = sides.next();

    let mut path = OffsetPathValue::None;
    let mut distance = LengthPct::Px(0.0);
    let mut rotate = OffsetRotate::Auto(0.0);
    let mut anchor = OffsetAnchor::Auto;

    // Walk the before-slash tokens. A function / `none` → path; a
    // length/percentage → distance; `auto`/`reverse`/`<angle>` (and `auto/reverse
    // <angle>`) → rotate.
    let mut i = 0;
    while i < before.len() {
        let c = &before[i];
        match c {
            Component::Function { .. } => {
                if let Some(p) = parse_offset_path_value(std::slice::from_ref(c), u) {
                    path = p;
                }
                i += 1;
            }
            Component::Keyword(k) if k.eq_ignore_ascii_case("none") => {
                path = OffsetPathValue::None;
                i += 1;
            }
            Component::Keyword(k) if k.eq_ignore_ascii_case("auto") => {
                // `auto` optionally followed by an <angle>.
                if let Some(a) = before.get(i + 1).and_then(comp_angle_rad) {
                    rotate = OffsetRotate::Auto(a);
                    i += 2;
                } else {
                    rotate = OffsetRotate::Auto(0.0);
                    i += 1;
                }
            }
            Component::Keyword(k) if k.eq_ignore_ascii_case("reverse") => {
                if let Some(a) = before.get(i + 1).and_then(comp_angle_rad) {
                    rotate = OffsetRotate::Auto(PI + a);
                    i += 2;
                } else {
                    rotate = OffsetRotate::Auto(PI);
                    i += 1;
                }
            }
            _ => {
                if let Some(a) = comp_angle_rad(c) {
                    rotate = OffsetRotate::Fixed(a);
                } else if let Some(d) = comp_length_pct(c, em, rem, vp) {
                    distance = d;
                }
                i += 1;
            }
        }
    }

    if let Some(after) = after {
        anchor = match after {
            [Component::Keyword(k)] if k.eq_ignore_ascii_case("auto") => OffsetAnchor::Auto,
            _ => parse_position(after, em, rem, vp)
                .map(|(x, y)| OffsetAnchor::Position(x, y))
                .unwrap_or(OffsetAnchor::Auto),
        };
    }

    *offset_mut(style) = OffsetPath {
        path,
        distance,
        rotate,
        anchor,
    };
}

/// E68-M1: parse `border-image-slice`: 1–4 `<number>`/`<percentage>` in CSS edge
/// order (1=all, 2=V H, 3=T H B, 4=T R B L), plus an optional `fill` keyword
/// anywhere. A unitless number is px (`percent=false`); `%` stores the fraction
/// (e.g. `0.1` for `10%`, `percent=true`). Returns `None` if no numeric value.
fn parse_border_image_slice(comps: &[Component]) -> Option<BorderImageSlice> {
    let mut fill = false;
    // Each side as (value, is_percent).
    let mut vals: Vec<(f32, bool)> = Vec::with_capacity(4);
    for c in comps {
        match c {
            Component::Keyword(k) if k.eq_ignore_ascii_case("fill") => fill = true,
            Component::Number(n) => vals.push((*n, false)),
            Component::Dimension { value, unit } if unit == "%" => {
                vals.push((*value / 100.0, true))
            }
            _ => return None,
        }
    }
    let (t, r, b, l) = match vals.as_slice() {
        [a] => (*a, *a, *a, *a),
        [v, h] => (*v, *h, *v, *h),
        [t, h, b] => (*t, *h, *b, *h),
        [t, r, b, l] => (*t, *r, *b, *l),
        _ => return None,
    };
    Some(BorderImageSlice {
        top: t.0,
        right: r.0,
        bottom: b.0,
        left: l.0,
        percent: [t.1, r.1, b.1, l.1],
        fill,
    })
}

/// E68-M2: parse `border-image-repeat`: 1–2 of `stretch`/`repeat`/`round`/`space`.
/// One value applies to both axes; two = `[horizontal, vertical]`. Returns `None`
/// (declaration ignored) on an unknown keyword or wrong arity.
fn parse_border_image_repeat(comps: &[Component]) -> Option<[BorderImageRepeat; 2]> {
    let kw = |c: &Component| -> Option<BorderImageRepeat> {
        match c {
            Component::Keyword(k) if k.eq_ignore_ascii_case("stretch") => {
                Some(BorderImageRepeat::Stretch)
            }
            Component::Keyword(k) if k.eq_ignore_ascii_case("repeat") => {
                Some(BorderImageRepeat::Repeat)
            }
            Component::Keyword(k) if k.eq_ignore_ascii_case("round") => {
                Some(BorderImageRepeat::Round)
            }
            Component::Keyword(k) if k.eq_ignore_ascii_case("space") => {
                Some(BorderImageRepeat::Space)
            }
            _ => None,
        }
    };
    match comps {
        [h] => {
            let v = kw(h)?;
            Some([v, v])
        }
        [h, v] => Some([kw(h)?, kw(v)?]),
        _ => None,
    }
}

/// E68-M2: parse `border-image-width`: 1–4 values in CSS edge order (1=all,
/// 2=V H, 3=T H B, 4=T R B L). Each value is `<number>` → `Number`, `<length>`
/// (px) → `Length`, `<percentage>` → `Percent(frac)`, or `auto` → `Auto`.
/// Returns the [top, right, bottom, left] array, or `None` if empty/unparsable.
fn parse_border_image_width(
    comps: &[Component],
    em_basis: f32,
    rem: f32,
    vp: Viewport,
) -> Option<[BorderImageWidth; 4]> {
    let one = |c: &Component| -> Option<BorderImageWidth> {
        match c {
            Component::Keyword(k) if k.eq_ignore_ascii_case("auto") => Some(BorderImageWidth::Auto),
            Component::Number(n) => Some(BorderImageWidth::Number(*n)),
            Component::Dimension { value, unit } if unit == "%" => {
                Some(BorderImageWidth::Percent(*value / 100.0))
            }
            // A length unit (px/em/rem/vw/…) folds to absolute px.
            _ => match comp_length_pct(c, em_basis, rem, vp)? {
                LengthPct::Px(v) => Some(BorderImageWidth::Length(v)),
                LengthPct::Percent(p) => Some(BorderImageWidth::Percent(p / 100.0)),
                LengthPct::Calc { px, percent } => Some(BorderImageWidth::Calc(px, percent / 100.0)),
            },
        }
    };
    let mut vals: Vec<BorderImageWidth> = Vec::with_capacity(4);
    for c in comps {
        vals.push(one(c)?);
    }
    match vals.as_slice() {
        [a] => Some([*a, *a, *a, *a]),
        [v, h] => Some([*v, *h, *v, *h]),
        [t, h, b] => Some([*t, *h, *b, *h]),
        [t, r, b, l] => Some([*t, *r, *b, *l]),
        _ => None,
    }
}

/// E68-M3: parse `border-image-outset`: 1–4 `<length>`s or `<number>`s (of border
/// widths) in CSS edge order.
fn parse_border_image_outset(
    comps: &[Component],
    em_basis: f32,
    rem: f32,
    vp: Viewport,
) -> Option<[BorderImageWidth; 4]> {
    let of = |w: &BorderImageWidth| matches!(w, BorderImageWidth::Number(_) | BorderImageWidth::Length(_));
    parse_border_image_width(comps, em_basis, rem, vp).filter(|v| v.iter().all(of))
}

/// E68-M3: parse a `border-image-source` value.
fn parse_border_image_source(comps: &[Component], u: grid::Units) -> Option<BgImage> {
    comps.iter().find_map(|c| match c {
        Component::Function { name, raw_args } => bg_image_from_function(name, raw_args, u),
        _ => None,
    })
}

/// E68-M3: parse the `border-image` shorthand. Grammar (subset):
/// `<source> || <slice> [ / <width> [ / <outset> ]? ]? || <repeat>`.
///
/// Strategy: split the component list on the `/` delimiter (a `Component::Raw("/")`)
/// into up to three groups. Group 0 mixes source + slice + repeat tokens; group 1
/// is the width; group 2 is the outset. We bucket group-0 tokens by kind — a
/// `url()`/gradient function → source, `stretch|repeat|round|space` keywords →
/// repeat, numbers/percentages/`fill` → slice — then parse each bucket with the
/// existing longhand helpers. Unspecified sub-properties reset to initial.
fn parse_border_image_shorthand(
    comps: &[Component],
    em_basis: f32,
    rem: f32,
    vp: Viewport,
) -> Option<BorderImage> {
    let u = grid::Units { em: em_basis, rem, vp };
    // The `<repeat>` keywords (`stretch|repeat|round|space`) can appear anywhere
    // but follow the slice/width/outset; pull them out first so they don't leak
    // into the slice/width/outset `/`-groups.
    let is_repeat_kw = |c: &Component| {
        matches!(c, Component::Keyword(k)
            if k.eq_ignore_ascii_case("stretch")
                || k.eq_ignore_ascii_case("repeat")
                || k.eq_ignore_ascii_case("round")
                || k.eq_ignore_ascii_case("space"))
    };
    let mut repeat_toks: Vec<Component> = Vec::new();
    let rest: Vec<Component> = comps
        .iter()
        .filter(|c| {
            if is_repeat_kw(c) {
                repeat_toks.push((*c).clone());
                false
            } else {
                true
            }
        })
        .cloned()
        .collect();

    // Split the remainder on `/` into groups (at most 3 are meaningful):
    // group 0 = source + slice, group 1 = width, group 2 = outset.
    let mut groups: Vec<Vec<Component>> = vec![Vec::new()];
    for c in &rest {
        if matches!(c, Component::Raw(s) if s == "/") {
            groups.push(Vec::new());
        } else {
            groups.last_mut().unwrap().push(c.clone());
        }
    }

    // Bucket group 0 into source + slice tokens.
    let mut source = None;
    let mut slice_toks: Vec<Component> = Vec::new();
    for c in &groups[0] {
        match c {
            Component::Function { .. } => {
                if source.is_none() {
                    source = parse_border_image_source(std::slice::from_ref(c), u);
                }
            }
            Component::Keyword(k) if k.eq_ignore_ascii_case("none") => {}
            _ => slice_toks.push(c.clone()),
        }
    }

    let mut bi = BorderImage { source, ..Default::default() };
    if !slice_toks.is_empty() {
        if let Some(s) = parse_border_image_slice(&slice_toks) {
            bi.slice = s;
        }
    }
    if !repeat_toks.is_empty() {
        if let Some(r) = parse_border_image_repeat(&repeat_toks) {
            bi.repeat = r;
        }
    }
    if let Some(g) = groups.get(1) {
        if !g.is_empty() {
            if let Some(w) = parse_border_image_width(g, em_basis, rem, vp) {
                bi.width = w;
            }
        }
    }
    if let Some(g) = groups.get(2) {
        if !g.is_empty() {
            if let Some(o) = parse_border_image_outset(g, em_basis, rem, vp) {
                bi.outset = o;
            }
        }
    }
    Some(bi)
}

// E42-M3: resolve a `list-style-type: <name>` ident against the registered
// `@counter-style` map on `style`. Returns the resolved data for an exact name
// match, else `None` (declaration leaves `list-style-type` unchanged).
fn resolve_custom_counter_style(
    comps: &[Component],
    counter_styles: &HashMap<String, crate::CounterStyleData>,
) -> Option<crate::CounterStyleData> {
    let name = match comps {
        [Component::Keyword(k)] => k.to_ascii_lowercase(),
        [Component::Function { name, raw_args }] if name.eq_ignore_ascii_case("symbols") => {
            return crate::counters::symbols_fn(raw_args); // E108-M6
        }
        // E108-M7: a string is the marker of every item.
        [Component::Str(s)] => {
            return Some(crate::CounterStyleData {
                system: crate::CounterSystem::Cyclic,
                symbols: vec![s.clone()],
                prefix: String::new(),
                suffix: Some(String::new()),
            })
        }
        _ => return None,
    };
    counter_styles.get(&name).cloned()
}

/// `list-style` shorthand subset: the `<list-style-type>` keyword and (E53-M1)
/// a `<list-style-image>` `url(...)` component, and (E108-M7) the position. A
/// bare `none` sets the type to `None` (we don't distinguish type-none vs
/// image-none).
fn apply_list_style_shorthand(style: &mut ComputedStyle, comps: &[Component]) {
    for c in comps {
        if let Component::Keyword(k) = c {
            if let Some(t) = list_style_type_of(std::slice::from_ref(c)) {
                style.list_style_type = t;
            } else if let Some(p) = list_style_position_of(k) {
                style.list_style_position = p;
            }
        }
    }
    // E53-M1: a `url(...)` component in the shorthand sets the marker image.
    if let Some(u) = list_style_image_url(comps) {
        style.list_style_image = Some(u.into_boxed_str());
    }
}

#[cfg(test)]
mod e34m3_tests {
    use super::*;
    use crate::computed::Display;

    fn kw(s: &str) -> Component {
        Component::Keyword(s.to_string())
    }

    #[test]
    fn display_two_value_syntax() {
        // E34-M3: <outer> <inner> → legacy value, either order.
        assert_eq!(as_display(&[kw("block"), kw("flow")]), Some(Display::Block));
        assert_eq!(
            as_display(&[kw("inline"), kw("flow-root")]),
            Some(Display::InlineBlock)
        );
        assert_eq!(
            as_display(&[kw("flow-root"), kw("block")]),
            Some(Display::FlowRoot)
        );
        assert_eq!(as_display(&[kw("inline"), kw("flow")]), Some(Display::Inline));
        assert_eq!(as_display(&[kw("block"), kw("flex")]), Some(Display::Flex));
        assert_eq!(
            as_display(&[kw("inline"), kw("grid")]),
            Some(Display::InlineGrid)
        );
        // lone inner / legacy keyword → block-flow
        assert_eq!(as_display(&[kw("flow")]), Some(Display::Block));
        assert_eq!(as_display(&[kw("run-in")]), Some(Display::Block));
        // bogus → None (caller leaves inherited/initial)
        assert_eq!(as_display(&[kw("frob"), kw("nicate")]), None);
        assert_eq!(as_display(&[kw("flex"), kw("inline-flex")]), None); // E141-M2
    }
}

// E48-M2
#[cfg(test)]
mod e48m2_tests {
    use super::*;

    fn bg_image(value: &str) -> BgImage {
        let u = grid::Units { em: 16.0, rem: 16.0, vp: Viewport::default() };
        let layers = parse_bg_image_list(&parse_component_values(value), u);
        assert_eq!(layers.len(), 1, "expected exactly one layer for {value:?}");
        layers.into_iter().next().unwrap().image
    }

    #[test]
    fn image_set_picks_1x() {
        // dpr=1 → smallest resolution >= 1x → the 1x candidate.
        assert_eq!(
            bg_image("image-set(url(a.png) 1x, url(b.png) 2x)"),
            BgImage::Url("a.png".to_string())
        );
        // order should not matter.
        assert_eq!(
            bg_image("image-set(url(b.png) 2x, url(a.png) 1x)"),
            BgImage::Url("a.png".to_string())
        );
    }

    #[test]
    fn image_set_missing_resolution_defaults_1x() {
        assert_eq!(
            bg_image("image-set(url(only.png))"),
            BgImage::Url("only.png".to_string())
        );
    }

    #[test]
    fn image_set_dppx_and_fallback() {
        // `dppx` parses as a resolution; 1dppx == 1x is chosen over 2dppx.
        assert_eq!(
            bg_image("image-set(url(a.png) 1dppx, url(b.png) 2dppx)"),
            BgImage::Url("a.png".to_string())
        );
        // No candidate >= 1x → fall back to the lowest available.
        assert_eq!(
            bg_image("image-set(url(hi.png) 3x, url(lo.png) 2x)"),
            BgImage::Url(format!("lo.png{}2", crate::DENSITY))
        );
    }

    #[test]
    fn image_set_ignores_type() {
        // A trailing `type("image/...")` is ignored (MVP).
        assert_eq!(
            bg_image("image-set(url(a.png) type(\"image/png\") 1x, url(b.png) 2x)"),
            BgImage::Url("a.png".to_string())
        );
    }

    #[test]
    fn webkit_image_set_alias() {
        assert_eq!(
            bg_image("-webkit-image-set(url(a.png) 1x, url(b.png) 2x)"),
            BgImage::Url("a.png".to_string())
        );
    }

    #[test]
    fn image_set_chosen_gradient() {
        // The chosen candidate may be a gradient; it recurses to that gradient.
        let img = bg_image("image-set(linear-gradient(red, blue) 1x, url(b.png) 2x)");
        assert!(matches!(img, BgImage::Gradient(_)), "expected gradient, got {img:?}");
    }

    #[test]
    fn plain_url_and_gradient_unchanged() {
        // Byte-identity: non-image-set values resolve exactly as before.
        assert_eq!(bg_image("url(x.png)"), BgImage::Url("x.png".to_string()));
        assert!(matches!(
            bg_image("linear-gradient(red, blue)"),
            BgImage::Gradient(_)
        ));
    }

    // E48-M3 ----------------------------------------------------------------

    /// The images of a `cross-fade()` and their weights in percent.
    fn faded(value: &str) -> Vec<(BgImage, i32)> {
        let BgImage::CrossFade(parts) = bg_image(value) else { panic!("{value}") };
        parts.into_iter().map(|(i, w)| (i, (w * 100.0).round() as i32)).collect()
    }

    /// E215-M5
    #[test]
    fn cross_fade_weights() {
        let url = |s: &str| BgImage::Url(s.to_string());
        let weights = |v: &str| faded(v).iter().map(|p| p.1).collect::<Vec<_>>();
        assert_eq!(faded("cross-fade(url(a) 30%, url(b))"), [(url("a"), 30), (url("b"), 70)]);
        assert_eq!(faded("-webkit-cross-fade(url(a), url(b), 0.25)"), [(url("a"), 75), (url("b"), 25)]);
        assert_eq!(weights("cross-fade(url(a), url(b))"), [50, 50]);
        assert_eq!(weights("cross-fade(50% red, green, linear-gradient(red, blue))"), [50, 25, 25]);
        assert_eq!(weights("cross-fade(calc(150%) red, 100% green)"), [50, 50]);
        assert_eq!(weights("cross-fade(20% red, image(green) 20%)"), [20, 20]);
    }

    /// E215-M6
    #[test]
    fn image_sets_choose() {
        let set = |v: &str| match bg_image(&format!("image-set({v})")) {
            BgImage::Url(url) => url,
            other => panic!("{other:?}"),
        };
        assert_eq!(set("'a' 2x, 'b' 96dpi"), "b");
        assert_eq!(set("'a' .5x, 'b' .25x"), format!("a{}0.5", crate::DENSITY));
        assert_eq!(set("'a' type('image/none'), url(b) type('image/png')"), "b");
        assert_eq!(set("'a' 0x, 'b' calc(-1 * 1x)"), "");
    }
}

// E54-M1 ------------------------------------------------------------------
#[cfg(test)]
mod e54m1_tests {
    use super::*;
    use std::collections::HashMap;

    /// Apply a single `z-index: <value>` declaration onto an initial style and
    /// return the resulting `z_index`.
    fn z_index_of(value: &str) -> Option<i32> {
        let decl = Declaration {
            name: "z-index".to_string(),
            value: starfish_css::Value {
                raw: value.to_string(),
                components: parse_component_values(value),
            },
            important: false,
        };
        let no_counter_styles = HashMap::new();
        let ctx = EmContext {
            parent_font_size: 16.0,
            root_font_size: 16.0,
            viewport: Viewport::from_width(800.0),
            counter_styles: &no_counter_styles,
        };
        let mut style = ComputedStyle::initial();
        apply_declaration(&mut style, &decl, ctx, &Default::default());
        style.z_index
    }

    #[test]
    fn z_index_integer() {
        assert_eq!(z_index_of("5"), Some(5));
    }

    #[test]
    fn z_index_auto_is_none() {
        // Initial is auto (None); `auto` keeps it None.
        assert_eq!(ComputedStyle::initial().z_index, None);
        assert_eq!(z_index_of("auto"), None);
    }

    #[test]
    fn z_index_negative() {
        assert_eq!(z_index_of("-1"), Some(-1));
    }
}

// E56-M3
#[cfg(test)]
mod e56m3_tests {
    use super::*;
    use crate::computed::TextWrap;

    fn kw(s: &str) -> Component {
        Component::Keyword(s.to_string())
    }

    #[test]
    fn hanging_punctuation_first_parses() {
        assert_eq!(hanging_punctuation_first_of(&[kw("first")]), Some(true));
        // `first` may appear with other keywords (last / force-end / allow-end).
        assert_eq!(
            hanging_punctuation_first_of(&[kw("first"), kw("last")]),
            Some(true)
        );
        assert_eq!(
            hanging_punctuation_first_of(&[kw("last"), kw("force-end")]),
            Some(false)
        );
        assert_eq!(hanging_punctuation_first_of(&[kw("none")]), Some(false));
        // bogus → None (declaration left untouched).
        assert_eq!(hanging_punctuation_first_of(&[kw("frob")]), None);
    }

    #[test]
    fn text_wrap_parses() {
        assert_eq!(text_wrap_of(&[kw("wrap")]), Some(TextWrap::Wrap));
        assert_eq!(text_wrap_of(&[kw("nowrap")]), Some(TextWrap::Nowrap));
        assert_eq!(text_wrap_of(&[kw("balance")]), Some(TextWrap::Balance));
        assert_eq!(text_wrap_of(&[kw("pretty")]), Some(TextWrap::Pretty));
        assert_eq!(text_wrap_of(&[kw("frob")]), None);
    }

    #[test]
    fn text_wrap_longhands_parse() {
        // text-wrap-mode.
        assert_eq!(text_wrap_mode_of(&[kw("nowrap")]), Some(TextWrap::Nowrap));
        assert_eq!(text_wrap_mode_of(&[kw("wrap")]), Some(TextWrap::Wrap));
        assert_eq!(text_wrap_mode_of(&[kw("balance")]), None);
        // text-wrap-style.
        assert_eq!(text_wrap_style_of(&[kw("balance")]), Some(TextWrap::Balance));
        assert_eq!(text_wrap_style_of(&[kw("pretty")]), Some(TextWrap::Pretty));
        assert_eq!(text_wrap_style_of(&[kw("stable")]), Some(TextWrap::Wrap));
        assert_eq!(text_wrap_style_of(&[kw("auto")]), Some(TextWrap::Wrap));
        assert_eq!(text_wrap_style_of(&[kw("nowrap")]), None);
    }

    #[test]
    fn text_wrap_shorthand_parses() {
        // Single keyword routes through text_wrap_of (unchanged).
        assert_eq!(text_wrap_shorthand_of(&[kw("balance")]), Some(TextWrap::Balance));
        assert_eq!(text_wrap_shorthand_of(&[kw("nowrap")]), Some(TextWrap::Nowrap));
        // Two values: mode + style; nowrap mode wins.
        assert_eq!(
            text_wrap_shorthand_of(&[kw("wrap"), kw("balance")]),
            Some(TextWrap::Balance)
        );
        assert_eq!(
            text_wrap_shorthand_of(&[kw("nowrap"), kw("pretty")]),
            Some(TextWrap::Nowrap)
        );
    }

    #[test]
    fn defaults_and_inheritance() {
        let parent = ComputedStyle::initial();
        // Defaults.
        assert!(!parent.hanging_punctuation_first);
        assert_eq!(parent.text_wrap, TextWrap::Wrap);
        // Both are inherited.
        let mut p = ComputedStyle::initial();
        p.hanging_punctuation_first = true;
        p.text_wrap = TextWrap::Balance;
        let child = p.inherit_from();
        assert!(child.hanging_punctuation_first);
        assert_eq!(child.text_wrap, TextWrap::Balance);
    }
}

// E71-M1: CSS Anchor Positioning parse ------------------------------------
#[cfg(test)]
mod e71m1_tests {
    use super::*;
    use std::collections::HashMap;

    fn apply(prop: &str, value: &str) -> ComputedStyle {
        let decl = Declaration {
            name: prop.to_string(),
            value: starfish_css::Value {
                raw: value.to_string(),
                components: parse_component_values(value),
            },
            important: false,
        };
        let no_counter_styles = HashMap::new();
        let ctx = EmContext {
            parent_font_size: 16.0,
            root_font_size: 16.0,
            viewport: Viewport::from_width(800.0),
            counter_styles: &no_counter_styles,
        };
        let mut style = ComputedStyle::initial();
        apply_declaration(&mut style, &decl, ctx, &Default::default());
        style
    }

    #[test]
    fn anchor_name_stores_with_dashes() {
        let s = apply("anchor-name", "--a");
        assert_eq!(s.anchor.as_ref().unwrap().name.as_deref(), Some("--a"));
    }

    #[test]
    fn top_anchor_function_parses_side() {
        let s = apply("top", "anchor(--a bottom)");
        let side = s.anchor.as_ref().unwrap().sides[0].as_ref().unwrap();
        assert_eq!(side.anchor.as_deref(), Some("--a"));
        assert_eq!(side.side, AnchorSideKw::Bottom);
        // The Length inset is left Auto so the normal path doesn't fight it.
        assert_eq!(s.top, Length::Auto);
    }

    #[test]
    fn plain_top_leaves_anchor_side_none() {
        let s = apply("top", "10px");
        // No AnchorData created at all for a plain inset.
        assert!(s.anchor.is_none());
        assert_eq!(s.top, Length::Px(10.0));
    }

    #[test]
    fn position_anchor_default() {
        let s = apply("position-anchor", "--ref");
        assert_eq!(
            s.anchor.as_ref().unwrap().default_anchor.as_deref(),
            Some("--ref")
        );
    }

    #[test]
    fn position_area_two_keywords() {
        let s = apply("position-area", "top center");
        let pa = s.anchor.as_ref().unwrap().position_area.unwrap();
        assert_eq!(pa.row, AreaBand::Start);
        assert_eq!(pa.col, AreaBand::Center);

        let s = apply("position-area", "bottom right");
        let pa = s.anchor.as_ref().unwrap().position_area.unwrap();
        assert_eq!(pa.row, AreaBand::End);
        assert_eq!(pa.col, AreaBand::End);
    }

    #[test]
    fn position_area_single_keyword() {
        let s = apply("position-area", "center");
        let pa = s.anchor.as_ref().unwrap().position_area.unwrap();
        assert_eq!(pa.row, AreaBand::Center);
        assert_eq!(pa.col, AreaBand::Center);

        // single physical keyword pins one axis, other defaults to Center.
        let s = apply("position-area", "left");
        let pa = s.anchor.as_ref().unwrap().position_area.unwrap();
        assert_eq!(pa.row, AreaBand::Center);
        assert_eq!(pa.col, AreaBand::Start);
    }

    // --- E71-M3: anchor-size() / inset-area / position-try ---

    #[test]
    fn anchor_size_width_stores_ref() {
        let s = apply("width", "anchor-size(--a height)");
        let r = s.anchor.as_ref().unwrap().size_w.as_ref().unwrap();
        assert_eq!(r.anchor.as_deref(), Some("--a"));
        assert_eq!(r.dim, AnchorDim::Height);
        // width Length left as Auto so layout uses the anchor dimension.
        assert_eq!(s.width, Length::Auto);
        assert!(s.anchor.as_ref().unwrap().size_h.is_none());
    }

    #[test]
    fn anchor_size_height_default_dim() {
        // omitted dim on the height property defaults to Height.
        let s = apply("height", "anchor-size(--a)");
        let r = s.anchor.as_ref().unwrap().size_h.as_ref().unwrap();
        assert_eq!(r.anchor.as_deref(), Some("--a"));
        assert_eq!(r.dim, AnchorDim::Height);
        assert_eq!(s.height, Length::Auto);
    }

    #[test]
    fn anchor_size_no_name_uses_default_anchor() {
        let s = apply("width", "anchor-size(width)");
        let r = s.anchor.as_ref().unwrap().size_w.as_ref().unwrap();
        assert_eq!(r.anchor, None);
        assert_eq!(r.dim, AnchorDim::Width);
    }

    #[test]
    fn plain_width_leaves_size_ref_none() {
        let s = apply("width", "100px");
        assert!(s.anchor.is_none());
        assert_eq!(s.width, Length::Px(100.0));
    }

    #[test]
    fn inset_area_aliases_position_area() {
        let s_alias = apply("inset-area", "bottom right");
        let pa_alias = s_alias.anchor.as_ref().unwrap().position_area.unwrap();
        let s_canon = apply("position-area", "bottom right");
        let pa_canon = s_canon.anchor.as_ref().unwrap().position_area.unwrap();
        assert_eq!(pa_alias, pa_canon);
        assert_eq!(pa_alias.row, AreaBand::End);
        assert_eq!(pa_alias.col, AreaBand::End);
    }

    #[test]
    fn position_try_flip_block_sets_flag() {
        let s = apply("position-try", "flip-block");
        let a = s.anchor.as_ref().unwrap();
        assert!(a.try_flip_block);
        assert!(!a.try_flip_inline);

        let s = apply("position-try", "flip-block flip-inline");
        let a = s.anchor.as_ref().unwrap();
        assert!(a.try_flip_block);
        assert!(a.try_flip_inline);

        let s = apply("position-try-fallbacks", "flip-inline");
        let a = s.anchor.as_ref().unwrap();
        assert!(!a.try_flip_block);
        assert!(a.try_flip_inline);
    }
}

// E84-M3
#[cfg(test)]
mod css_wide_tests {
    use super::*;

    /// Known properties a CSS-wide keyword is still ignored for: longhands that
    /// set one axis of a per-layer list (no per-field copy).
    const UNSUPPORTED: &[&str] = &[
        "background-repeat",
        "background-origin",
        "background-clip",
        "-webkit-background-clip",
        "background-attachment",
        "transition-behavior",
        "transition-property",
        "transition-duration",
        "transition-delay",
        "transition-timing-function",
    ];

    /// Drift guard: every property name `apply_declaration` matches is either in
    /// `copy_property`'s table or listed in `UNSUPPORTED` (scans this file's
    /// source for the match arms). It cannot check the copied fields.
    #[test]
    fn css_wide_table_covers_apply_declaration() {
        let src = include_str!("properties.rs");
        let body = src
            .split("pub(crate) fn apply_declaration(")
            .nth(1)
            .unwrap();
        let body = &body[..body.find("\n}\n").unwrap()];
        let init = ComputedStyle::initial();
        let mut seen = 0;
        for line in body.lines() {
            let Some(arm) = line.strip_prefix("        \"") else {
                continue;
            };
            let Some((names, _)) = arm.split_once("=>") else {
                continue;
            };
            for name in names.split('|').map(|n| n.trim().trim_matches('"')) {
                seen += 1;
                let copied = copy_property(&mut init.clone(), &init, name);
                assert_eq!(copied, !UNSUPPORTED.contains(&name), "{name}");
            }
        }
        assert!(seen > 250, "arm scan found only {seen} names");
    }

    /// E87-M2: the `border*` properties are applied before the arm match, so
    /// the scan above can't see them — every side × part takes the keywords.
    #[test]
    fn css_wide_table_covers_border_sides() {
        let init = ComputedStyle::initial();
        let sides = ",-top,-right,-bottom,-left,-block,-inline,\
                     -block-start,-block-end,-inline-start,-inline-end";
        for side in sides.split(',') {
            for part in ["", "-width", "-style", "-color"] {
                let name = format!("border{side}{part}");
                assert!(copy_property(&mut init.clone(), &init, &name), "{name}");
            }
        }
        let mut s = init.clone();
        assert!(!copy_property(&mut s, &init, "border-middle-color"));
    }
}

#[cfg(test)]
mod e92_tests {
    use super::*;
    use std::collections::HashMap;

    fn layer(value: &str) -> BackgroundLayer {
        let decl = Declaration {
            name: "background".to_string(),
            value: starfish_css::Value {
                raw: value.to_string(),
                components: parse_component_values(value),
            },
            important: false,
        };
        let no_counter_styles = HashMap::new();
        let ctx = EmContext {
            parent_font_size: 16.0,
            root_font_size: 16.0,
            viewport: Viewport::from_width(800.0),
            counter_styles: &no_counter_styles,
        };
        let mut style = ComputedStyle::initial();
        apply_declaration(&mut style, &decl, ctx, &Default::default());
        style.background_layers[0].clone()
    }

    /// E92-M7: the `background` shorthand keeps position / size / repeat /
    /// attachment / boxes (it dropped everything but colour and image).
    #[test]
    fn background_shorthand_layer_parts() {
        use LengthPct::{Percent, Px};
        let l = layer("url(a.png) right center/contain no-repeat");
        assert_eq!(l.position, (Percent(100.0), Percent(50.0)));
        assert_eq!(l.size, BgSize::Contain);
        assert_eq!(l.repeat, BgRepeat::NoRepeat);
        let l = layer("#fff url(a.png) no-repeat 0 -20px / 10px 5px fixed padding-box content-box");
        assert_eq!(l.position, (Px(0.0), Px(-20.0)));
        assert_eq!(
            l.size,
            BgSize::Explicit(BgSizeAxis::Length(LengthPct::Px(10.0)), BgSizeAxis::Length(LengthPct::Px(5.0)))
        );
        assert_eq!(l.attachment, BgAttachment::Fixed);
        assert_eq!(
            (l.origin, l.clip),
            (BgGeometryBox::PaddingBox, BgGeometryBox::ContentBox)
        );
        assert_eq!(layer("url(a.png) repeat-x").repeat, BgRepeat::RepeatX);
        assert_eq!(
            layer("url(a.png) no-repeat repeat").repeat,
            BgRepeat::RepeatY
        );
        // Defaults stay when the shorthand gives none.
        let l = layer("url(a.png)");
        assert_eq!(
            (l.position, l.size, l.repeat),
            ((Percent(0.0), Percent(0.0)), BgSize::Auto, BgRepeat::Repeat)
        );
    }

    /// E92-M7: the 3- / 4-value `<position>` with edge offsets; 2 values keep
    /// their positional meaning.
    #[test]
    fn position_edge_offsets() {
        use LengthPct::{Calc, Percent, Px};
        let vp = Viewport::from_width(800.0);
        let pos = |v: &str| parse_position(&parse_component_values(v), 16.0, 16.0, vp).unwrap();
        assert_eq!(pos("left 10px"), (Percent(0.0), Px(10.0)));
        assert_eq!(pos("left 10px top 5px"), (Px(10.0), Px(5.0)));
        assert_eq!(pos("right 10% bottom"), (Percent(90.0), Percent(100.0)));
        assert_eq!(pos("right 0.1em center"), (Calc { px: -1.6, percent: 100.0 }, Percent(50.0)));
        assert_eq!(pos("center top 4px"), (Percent(50.0), Px(4.0)));
    }
}

#[cfg(test)]
mod e95_tests {
    use super::*;
    use std::collections::HashMap;

    fn shadows(value: &str, start: Vec<BoxShadow>) -> Vec<BoxShadow> {
        let decl = Declaration {
            name: "box-shadow".to_string(),
            value: starfish_css::Value {
                raw: value.to_string(),
                components: parse_component_values(value),
            },
            important: false,
        };
        let no_counter_styles = HashMap::new();
        let ctx = EmContext {
            parent_font_size: 16.0,
            root_font_size: 16.0,
            viewport: Viewport::from_width(800.0),
            counter_styles: &no_counter_styles,
        };
        let mut style = ComputedStyle::initial();
        style.box_shadow = start;
        apply_declaration(&mut style, &decl, ctx, &Default::default());
        style.box_shadow
    }

    /// E95-M3: every comma-separated layer is kept, in order, with `inset`
    /// anywhere in a layer.
    #[test]
    fn box_shadow_list_and_inset() {
        let s = shadows(
            "0 0 0 4px red, inset 1px 2px 3px blue, 5px 6px green inset",
            vec![],
        );
        assert_eq!(s.len(), 3);
        assert_eq!((s[0].spread, s[0].inset), (4.0, false));
        assert_eq!(
            s[0].color,
            Rgba {
                r: 255,
                g: 0,
                b: 0,
                a: 255
            }
        );
        let s1 = (s[1].offset_x, s[1].offset_y, s[1].blur, s[1].inset);
        assert_eq!(s1, (1.0, 2.0, 3.0, true));
        assert_eq!((s[2].offset_x, s[2].offset_y, s[2].inset), (5.0, 6.0, true));
    }

    /// E95-M3: `none` clears; an invalid layer drops the whole declaration.
    #[test]
    fn box_shadow_none_and_invalid() {
        let one = shadows("1px 1px red", vec![]);
        assert_eq!(one.len(), 1);
        assert!(shadows("none", one.clone()).is_empty());
        assert_eq!(shadows("9px 9px blue, 2px", one.clone()), one);
        assert_eq!(shadows("9px 9px blue, none", one.clone()), one);
    }
}

#[cfg(test)]
mod e107_tests {
    use super::*;
    use crate::computed::TrackSize;
    use std::collections::HashMap;

    /// Apply `decls` (`name: value` pairs, in order) onto the initial style.
    fn apply_all(decls: &[(&str, &str)]) -> ComputedStyle {
        let no_counter_styles = HashMap::new();
        let ctx = EmContext {
            parent_font_size: 16.0,
            root_font_size: 16.0,
            viewport: Viewport::from_width(800.0),
            counter_styles: &no_counter_styles,
        };
        let mut style = ComputedStyle::initial();
        for (name, value) in decls {
            apply_declaration(&mut style, &decl(name, value), ctx, &Default::default());
        }
        style
    }

    fn decl(name: &str, value: &str) -> Declaration {
        Declaration {
            name: name.to_string(),
            value: starfish_css::Value {
                raw: value.to_string(),
                components: parse_component_values(value),
            },
            important: false,
        }
    }

    fn apply(name: &str, value: &str) -> ComputedStyle {
        apply_all(&[(name, value)])
    }

    fn width_px(value: &str) -> f32 {
        match apply("width", value).width {
            Length::Px(v) => v,
            other => panic!("{value}: {other:?}"),
        }
    }

    /// E107-M5: absolute units at 96px/in, ex/ch ≈ 0.5em, logical / dynamic
    /// viewport u, also inside calc() and at the other length sites.
    #[test]
    fn length_units() {
        let near = |a: f32, b: f32| (a - b).abs() < 1e-3;
        assert!(near(width_px("1in"), 96.0));
        assert!(near(width_px("2.54cm"), 96.0));
        assert!(near(width_px("25.4mm"), 96.0));
        assert!(near(width_px("101.6Q"), 96.0));
        assert!(near(width_px("72pt"), 96.0));
        assert!(near(width_px("6pc"), 96.0));
        assert!(near(width_px("2ex"), 16.0));
        assert!(near(width_px("2ch"), 16.0));
        assert!(near(width_px("10vi"), 80.0));
        assert!(near(width_px("10vb"), 60.0));
        assert!(near(width_px("10dvh"), 60.0));
        assert!(near(width_px("calc(1in + 1px)"), 97.0));
        assert_eq!(apply("width", "1lx").width, ComputedStyle::initial().width);
        assert!(near(apply("font-size", "12pt").font_size, 16.0));
        assert_eq!(apply("text-indent", "1in").text_indent, LengthPct::Px(96.0));
        assert_eq!(
            apply("line-height", "12pt").line_height,
            LineHeight::Px(16.0)
        );
        assert_eq!(
            apply("grid-template-columns", "1in 1fr").grid_template_columns,
            vec![TrackSize::Px(96.0), TrackSize::Fr(1.0)]
        );
    }

    /// E135-M1: a negative size and a unitless `flex` basis other than 0 are
    /// invalid; a math function's negative result is not.
    #[test]
    fn negative_sizes_and_unitless_bases_are_invalid() {
        let last = |name: &str, v: &str| apply_all(&[(name, "9px"), (name, v)]);
        for v in ["-1px", "-1%", "-1em"] {
            assert_eq!(last("width", v).width, Length::Px(9.0), "{v}");
            assert_eq!(last("height", v).height, Length::Px(9.0), "{v}");
            assert_eq!(last("min-height", v).min_height, Length::Px(9.0), "{v}");
            assert_eq!(last("max-height", v).max_height, Length::Px(9.0), "{v}");
            assert_eq!(last("flex-basis", v).flex_basis, Length::Px(9.0), "{v}");
        }
        assert_eq!(last("max-width", "calc(-1px)").max_width, Length::Px(-1.0));
        let flex = |v: &str| {
            let s = apply_all(&[("flex", "2 3 9px"), ("flex", v)]);
            (s.flex_grow, s.flex_shrink, s.flex_basis)
        };
        for v in ["0 0 4", "0 1 1", "1 1 0 0", "1 1 -5px", "1 2px 3px", "1 0% 1"] {
            assert_eq!(flex(v), (2.0, 3.0, Length::Px(9.0)), "{v}");
        }
        assert_eq!(flex("0 1 0"), (0.0, 1.0, Length::Px(0.0)));
        assert_eq!(flex("1"), (1.0, 1.0, Length::Percent(0.0))); // E141-M2
    }

    #[test]
    fn order_and_flex_flow() {
        assert_eq!(apply("order", "-2").order, -2);
        assert_eq!(apply("order", "1.5").order, 0);
        let s = apply("flex-flow", "wrap column");
        assert_eq!(
            (s.flex_direction, s.flex_wrap),
            (FlexDirection::Column, FlexWrap::Wrap)
        );
        let s = apply_all(&[("flex-flow", "column wrap"), ("flex-flow", "row-reverse")]);
        assert_eq!(
            (s.flex_direction, s.flex_wrap),
            (FlexDirection::RowReverse, FlexWrap::Nowrap)
        );
        let s = apply_all(&[("flex-flow", "column"), ("flex-flow", "row row")]);
        assert_eq!(
            s.flex_direction,
            FlexDirection::Column,
            "invalid value ignored"
        );
    }

    #[test]
    fn inset_shorthand() {
        let s = apply("inset", "1px 2px");
        assert_eq!(
            [s.top, s.right, s.bottom, s.left],
            [
                Length::Px(1.0),
                Length::Px(2.0),
                Length::Px(1.0),
                Length::Px(2.0)
            ]
        );
        let s = apply_all(&[("inset", "3px"), ("inset", "auto")]);
        assert_eq!(s.left, Length::Auto);
    }

    #[test]
    fn corner_radii() {
        let s = apply("border-top-left-radius", "4px");
        assert_eq!(s.border_radius, [4.0, 0.0, 0.0, 0.0]);
        assert!(s.border_radius_v.is_none());
        let s = apply("border-bottom-right-radius", "10% 5px");
        assert_eq!(s.border_radius_pct, [0.0, 0.0, 10.0, 0.0]);
        let v = s.border_radius_v.as_deref().unwrap();
        assert_eq!((v[0][2], v[1][2]), (5.0, 0.0));
        // Circular corners set later collapse the vertical radii again.
        let s = apply_all(&[
            ("border-radius", "1px / 2px"),
            ("border-radius", "0"),
            ("border-top-right-radius", "3px"),
        ]);
        assert!(s.border_radius_v.is_none());
        assert_eq!(
            apply("border-top-left-radius", "-1px").border_radius,
            [0.0; 4]
        );
        // Flow-relative corners follow direction and writing mode.
        assert_eq!(
            apply("border-start-end-radius", "2px").border_radius,
            [0.0, 2.0, 0.0, 0.0]
        );
        let s = apply_all(&[("direction", "rtl"), ("border-start-start-radius", "2px")]);
        assert_eq!(s.border_radius, [0.0, 2.0, 0.0, 0.0]);
        let s = apply_all(&[
            ("writing-mode", "vertical-rl"),
            ("border-end-end-radius", "2px"),
        ]);
        assert_eq!(s.border_radius, [0.0, 0.0, 0.0, 2.0]);
        // `inherit` on one corner copies only that corner.
        let parent = apply("border-radius", "1px 2px 3px 4px");
        let mut child = apply("border-radius", "9px");
        assert!(copy_property(
            &mut child,
            &parent,
            "border-bottom-left-radius"
        ));
        assert_eq!(child.border_radius, [9.0, 9.0, 9.0, 4.0]);
    }

    #[test]
    fn cursor_and_user_select() {
        let kw = |s: &ComputedStyle| CURSOR_KEYWORDS[s.cursor as usize];
        assert_eq!(kw(&apply("cursor", "pointer")), "pointer");
        assert_eq!(
            kw(&apply("cursor", "url(a.cur) 2 2, url(b.png), move")),
            "move"
        );
        assert_eq!(kw(&apply("cursor", "bogus")), "auto");
        assert_eq!(kw(&apply("cursor", "pointer").inherit_from()), "pointer");
        let s = apply("user-select", "none");
        assert_eq!(USER_SELECT_KEYWORDS[s.user_select as usize], "none");
        assert_eq!(s.inherit_from().user_select, 0, "not inherited");
        // `@supports (cursor: pointer)` now holds.
        assert!(declaration_supported(
            &decl("cursor", "pointer"),
            Viewport::from_width(800.0)
        ));
    }

    #[test]
    fn grid_template_shorthand() {
        let s = apply("grid-template", "100px auto / 1fr 2fr");
        assert_eq!(
            s.grid_template_rows,
            vec![TrackSize::Px(100.0), TrackSize::Auto]
        );
        assert_eq!(
            s.grid_template_columns,
            vec![TrackSize::Fr(1.0), TrackSize::Fr(2.0)]
        );
        let s = apply("grid-template", "\"a a\" 40px \"b c\" / 1fr 1fr");
        assert_eq!(s.grid_template_areas, vec![vec!["a", "a"], vec!["b", "c"]]);
        assert_eq!(
            s.grid_template_rows,
            vec![TrackSize::Px(40.0), TrackSize::Auto]
        );
        assert_eq!(s.grid_template_columns.len(), 2);
        let s = apply_all(&[("grid-template", "10px / 20px"), ("grid-template", "none")]);
        assert!(s.grid_template_rows.is_empty() && s.grid_template_columns.is_empty());
        // No slash in the track form, or two sizes after one string → invalid.
        let s = apply_all(&[("grid-template", "10px / 20px"), ("grid-template", "30px")]);
        assert_eq!(s.grid_template_rows, vec![TrackSize::Px(10.0)]);
        let s = apply_all(&[
            ("grid-template", "10px / 20px"),
            ("grid-template", "\"a\" 1px 2px"),
        ]);
        assert_eq!(s.grid_template_rows, vec![TrackSize::Px(10.0)]);
    }

    #[test]
    fn logical_max_size_none() {
        let s = apply_all(&[("max-inline-size", "10px"), ("max-inline-size", "none")]);
        assert_eq!(s.max_width, Length::Auto);
        let s = apply_all(&[("max-block-size", "10px"), ("max-block-size", "auto")]);
        assert_eq!(s.max_height, Length::Px(10.0), "auto is invalid on max-*");
    }
}

#[cfg(test)]
mod e107_m7_tests {
    use super::declaration_valid;

    #[test]
    fn declaration_validity_probe() {
        // Valid, including values equal to the initial value.
        for (p, v) in [
            ("columns", "10px 2 / 100px"), // E214-M4
            ("column-height", "auto"),
            ("row-rule", "1px solid red, repeat(auto, 2px dashed)"), // E214-M1
            ("rule-inset", "1px 2px / overlap-join"),
            ("column-rule", "1px solid color-mix(in srgb, currentcolor, white)"),
            ("max-height", "none"),
            ("max-height", "10px"),
            ("z-index", "auto"),
            ("float", "none"),
            ("order", "0"),
            ("line-height", "normal"),
            ("margin-top", "0"),
            ("width", "fit-content"), // E108-M4
            ("grid-auto-flow", "column dense"),
            ("grid-auto-columns", "1fr 20px"),
            ("fit-tolerance", "normal"), // E213-M1
            ("grid-lanes-direction", "normal"),
            ("grid-lanes-direction", "column track-reverse"),
            ("grid-lanes-pack", "normal"),
            ("aspect-ratio", "auto 1 / 2"), // E108-M7
            ("empty-cells", "show"),
            ("width", "stretch"), // E122-M1: judged by the grammar
            ("padding-block", "0 1px"),
            ("border-inline", "thin solid currentcolor"),
        ] {
            assert_eq!(declaration_valid(p, v), Some(true), "{p}: {v}");
        }
        // Invalid for a judged longhand.
        for (p, v) in [
            ("fit-tolerance", "10px 20px"),
            ("flow-tolerance", "-1px"),
            ("grid-lanes-direction", "normal track-reverse"),
            ("grid-lanes-pack", "normal dense"),
            ("grid-template-columns", "auto repeat(auto-fill, auto)"),
            ("max-height", "auto"),
            ("z-index", "1.5"),
            ("float", "middle"),
            ("order", "1px"),
            ("line-height", "red"),
            // Extra components or a bad math function are still judged.
            ("width", "min-content available"),
            ("margin-top", "calc(2em + 3ex) auto"),
            ("margin-left", "min()"),
            ("margin-left", "min(1px, 0s)"),
            ("top", "min-content"),
            // E108-M7
            ("aspect-ratio", "auto 1 / 1 auto"),
            ("aspect-ratio", "16 / auto"),
            ("grid-template-areas", "\"a b\" \"c\""),
            ("grid-template-areas", "\"a\" none"),
            ("empty-cells", "none"),
            ("overflow-block", "hidden scroll"),
            // E122-M1
            ("inline-size", "-10px"),
            ("border-block-end-width", "10"),
            ("border-block-color", "auto"),
            ("margin-inline", "10px auto 20px"),
            ("border", "thin double green 1px"),
        ] {
            assert_eq!(declaration_valid(p, v), Some(false), "{p}: {v}");
        }
        // E141-M2
        let bad = [("direction", "ltr rtl"), ("grid-template-areas", "'$'"), ("flex-grow", "-1")];
        for (p, v) in bad {
            assert_eq!(declaration_valid(p, v), Some(false), "{p}: {v}");
        }
        // Valid values the cascade doesn't apply stay undecided (E98-M6).
        // E140-M8
        assert_eq!(declaration_valid("letter-spacing", "calc(4% + 5px)"), Some(true));
        assert_eq!(declaration_valid("word-spacing", "20"), Some(false));
        assert_eq!(declaration_valid("--x", "anything"), Some(true));
        assert_eq!(declaration_valid("width", "var(--w)"), None);
        assert_eq!(declaration_valid("no-such-property", "1"), None);
        // E108-M6
        assert_eq!(declaration_valid("outline-width", "auto"), Some(false));
        assert_eq!(declaration_valid("clip", "rect(10px, 20px, 30px)"), Some(false));
        assert_eq!(declaration_valid("text-wrap", "auto"), Some(true));
    }
}
