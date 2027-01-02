//! `element.style` and `element.classList` host objects. `style` is a
//! `CSSStyleDeclaration` (E107-M6: a registered class whose prototype carries
//! the methods and property accessors) over the element's `style` attribute;
//! `classList` is built fresh per access. Both read/write the attribute string
//! each call (no live CSSOM / DOMTokenList). Writing `style` is what the
//! cascade's inline-style hook (E4-M2 §6) renders.

use std::cell::RefCell;
use std::collections::HashMap;

use boa_engine::class::{Class, ClassBuilder};
use boa_engine::property::Attribute;
use boa_engine::{
    js_string, Context, Finalize, JsData, JsNativeError, JsObject, JsResult, JsString, JsValue,
    NativeFunction, Trace,
};
use starfish_css::property_name as prop_name;
use starfish_style::shorthands;

use super::NodeHandle;

/// E107-M6: the CSS properties exposed as `style` accessors, under their kebab-case
/// name and its camelCase form (`float` also as `cssFloat`); those of
/// `starfish_css::PREFIXED` also with the prefix.
// The ones the cascade does not know are there for scripts that keep a value in
// them or look whether they exist.
pub(crate) const STYLE_PROPS: &[&str] = &[
    "-webkit-box-align", "-webkit-box-direction", "-webkit-box-flex", "-webkit-box-orient",
    "-webkit-box-pack", "-webkit-font-smoothing", "-webkit-line-clamp",
    "-webkit-tap-highlight-color", "-webkit-text-fill-color", "-webkit-text-stroke",
    "-webkit-text-stroke-color", "-webkit-text-stroke-width", "-webkit-user-drag", "accent-color",
    "align-content", "align-items", "align-self", "all", "anchor-name", "anchor-scope", "animation",
    "animation-composition", "animation-delay", "animation-direction", "animation-duration",
    "animation-fill-mode", "animation-iteration-count", "animation-name", "animation-play-state",
    "animation-timing-function", "appearance", "aspect-ratio", "backdrop-filter",
    "backface-visibility", "background", "background-attachment", "background-blend-mode",
    "background-clip", "background-color", "background-image", "background-origin",
    "background-position", "background-position-x", "background-position-y", "background-repeat",
    "background-size", "block-size", "block-ellipsis", "border", "border-block", "border-block-color",
    "border-block-end", "border-block-end-color", "border-block-end-style",
    "border-block-end-width", "border-block-start", "border-block-start-color",
    "border-block-start-style", "border-block-start-width", "border-block-style",
    "border-block-width", "border-bottom", "border-bottom-color", "border-bottom-left-radius",
    "border-bottom-right-radius", "border-bottom-style", "border-bottom-width", "border-collapse",
    "border-color", "border-end-end-radius", "border-end-start-radius", "border-image",
    "border-image-outset", "border-image-repeat", "border-image-slice", "border-image-source",
    "border-image-width", "border-inline", "border-inline-color", "border-inline-end",
    "border-inline-end-color", "border-inline-end-style", "border-inline-end-width",
    "border-inline-start", "border-inline-start-color", "border-inline-start-style",
    "border-inline-start-width", "border-inline-style", "border-inline-width", "border-left",
    "border-left-color", "border-left-style", "border-left-width", "border-radius", "border-right",
    "border-right-color", "border-right-style", "border-right-width", "border-spacing",
    "border-start-end-radius", "border-start-start-radius", "border-style", "border-top",
    "border-top-color", "border-top-left-radius", "border-top-right-radius", "border-top-style",
    "border-top-width", "border-width", "bottom", "box-shadow", "box-sizing", "break-after",
    "break-before", "break-inside", "caption-side", "caret-color", "clear", "clip", "clip-path",
    "clip-rule", "color", "color-scheme", "column-count", "column-fill", "column-gap", "column-height",
    "column-rule", "column-rule-break", "column-rule-color", "column-rule-inset",
    "column-rule-inset-cap", "column-rule-inset-cap-end", "column-rule-inset-cap-start",
    "column-rule-inset-end", "column-rule-inset-junction", "column-rule-inset-junction-end",
    "column-rule-inset-junction-start", "column-rule-inset-start", "column-rule-style",
    "column-rule-visibility-items", "column-rule-width", "column-span", "column-width", "column-wrap", "columns",
    "contain", "contain-intrinsic-block-size", "contain-intrinsic-height",
    "contain-intrinsic-inline-size", "contain-intrinsic-size", "contain-intrinsic-width",
    "container", "container-name", "container-type", "content", "content-visibility", "continue",
    "counter-increment", "counter-reset", "counter-set", "cursor", "direction", "display",
    "dominant-baseline", "empty-cells", "field-sizing", "fill", "fill-opacity", "fill-rule",
    "filter", "fit-tolerance", "flex", "flex-basis", "flex-direction", "flex-flow", "flex-grow",
    "flex-shrink", "flex-wrap", "float", "flow-tolerance", "font", "font-family",
    "font-feature-settings", "font-kerning", "font-optical-sizing", "font-palette", "font-size",
    "font-size-adjust", "font-stretch", "font-style", "font-synthesis",
    "font-synthesis-small-caps", "font-synthesis-style", "font-synthesis-weight", "font-variant",
    "font-variant-alternates", "font-variant-caps", "font-variant-east-asian",
    "font-variant-ligatures", "font-variant-numeric", "font-variant-position",
    "font-variation-settings", "font-weight", "forced-color-adjust", "gap", "grid", "grid-area",
    "grid-auto-columns", "grid-auto-flow", "grid-auto-rows", "grid-column", "grid-column-end",
    "grid-column-gap", "grid-column-start", "grid-gap", "grid-lanes-direction", "grid-lanes-pack",
    "grid-row", "grid-row-end", "grid-row-gap", "grid-row-start", "grid-template",
    "grid-template-areas", "grid-template-columns", "grid-template-rows", "hanging-punctuation",
    "height", "hyphenate-character", "hyphens", "image-orientation", "image-rendering",
    "initial-letter", "inline-size", "inset", "inset-block", "inset-block-end",
    "inset-block-start", "inset-inline", "inset-inline-end", "inset-inline-start",
    "interpolate-size", "isolation", "justify-content", "justify-items", "justify-self", "left",
    "letter-spacing", "line-break", "line-clamp", "line-height", "list-style", "list-style-image",
    "list-style-position", "list-style-type", "margin", "margin-block", "margin-block-end",
    "margin-block-start", "margin-bottom", "margin-inline", "margin-inline-end",
    "margin-inline-start", "margin-left", "margin-right", "margin-top", "margin-trim", "marker", "marker-end",
    "marker-mid", "marker-start", "mask", "mask-clip", "mask-composite", "mask-image", "mask-mode",
    "mask-origin", "mask-position", "mask-repeat", "mask-size", "math-style", "max-block-size",
    "max-height", "max-inline-size", "max-lines", "max-width", "min-block-size", "min-height",
    "min-inline-size", "min-width", "mix-blend-mode", "object-fit", "object-position",
    "object-view-box", "offset", "offset-anchor", "offset-distance", "offset-path",
    "offset-rotate", "opacity", "order", "orphans", "outline", "outline-color", "outline-offset",
    "outline-style", "outline-width", "overflow", "overflow-block", "overflow-clip-margin",
    "overflow-inline", "overflow-wrap", "overflow-x", "overflow-y", "overscroll-behavior",
    "overscroll-behavior-block", "overscroll-behavior-inline", "overscroll-behavior-x",
    "overscroll-behavior-y", "padding", "padding-block", "padding-block-end",
    "padding-block-start", "padding-bottom", "padding-inline", "padding-inline-end",
    "padding-inline-start", "padding-left", "padding-right", "padding-top", "page",
    "page-break-after", "page-break-before", "page-break-inside", "paint-order", "perspective",
    "perspective-origin", "place-content", "place-items", "place-self", "pointer-events",
    "position", "position-anchor", "position-area", "position-try", "position-try-fallbacks", "position-try-order",
    "position-visibility",
    "quotes", "resize", "right", "rotate", "row-gap", "row-rule", "row-rule-break",
    "row-rule-color", "row-rule-inset", "row-rule-inset-cap", "row-rule-inset-cap-end",
    "row-rule-inset-cap-start", "row-rule-inset-end", "row-rule-inset-junction",
    "row-rule-inset-junction-end", "row-rule-inset-junction-start", "row-rule-inset-start",
    "row-rule-style", "row-rule-visibility-items", "row-rule-width", "ruby-align", "ruby-overhang",
    "ruby-position", "rule", "rule-break",
    "rule-color", "rule-inset", "rule-inset-cap", "rule-inset-end", "rule-inset-junction",
    "rule-inset-start", "rule-overlap", "rule-style", "rule-visibility-items", "rule-width",
    "scale", "scroll-behavior", "scroll-margin", "scroll-margin-block", "scroll-margin-block-end",
    "scroll-margin-block-start", "scroll-margin-bottom", "scroll-margin-inline",
    "scroll-margin-inline-end", "scroll-margin-inline-start", "scroll-margin-left",
    "scroll-margin-right", "scroll-margin-top", "scroll-padding", "scroll-padding-block",
    "scroll-padding-block-end", "scroll-padding-block-start", "scroll-padding-bottom",
    "scroll-padding-inline", "scroll-padding-inline-end", "scroll-padding-inline-start",
    "scroll-padding-left", "scroll-padding-right", "scroll-padding-top", "scroll-snap-align",
    "scroll-snap-stop", "scroll-snap-type", "scrollbar-color", "scrollbar-gutter",
    "scrollbar-width", "shape-margin", "shape-outside", "shape-rendering", "speak",
    "stop-color", "stop-opacity", "stroke", "stroke-dasharray", "stroke-dashoffset",
    "stroke-linecap", "stroke-linejoin", "stroke-miterlimit", "stroke-opacity", "stroke-width",
    "tab-size", "table-layout", "text-align", "text-align-last", "text-anchor", "text-box",
    "text-box-edge", "text-box-trim", "text-decoration",
    "text-decoration-color", "text-decoration-inset", "text-decoration-line",
    "text-decoration-skip-ink", "text-decoration-skip-spaces", "text-decoration-style", "text-decoration-thickness", "text-emphasis", "text-emphasis-color",
    "text-emphasis-position", "text-emphasis-style", "text-indent", "text-justify",
    "text-orientation", "text-overflow", "text-shadow", "text-size-adjust", "text-spacing-trim",
    "text-transform", "text-underline-offset", "text-underline-position", "text-wrap",
    "text-wrap-mode", "text-wrap-style", "top", "touch-action", "transform", "transform-box",
    "transform-origin", "transform-style", "transition", "transition-behavior", "transition-delay",
    "transition-duration", "transition-property", "transition-timing-function", "translate",
    "unicode-bidi", "user-select", "vector-effect", "vertical-align", "view-transition-class",
    "view-transition-group", "view-transition-name",
    "visibility", "white-space", "white-space-collapse", "widows", "width", "will-change",
    "word-break", "word-spacing", "word-wrap", "writing-mode", "z-index", "zoom",
];

/// A declaration of the `style` attribute: `(name, value, important)`.
type Decl = (String, String, bool);

/// E107-M6: `color` and the single-`<color>` `*-color` longhands, whose
/// values are validated and serialised as CSS Color 4 / CSSOM do.
fn is_color_prop(p: &str) -> bool {
    p == "color"
        || (p.ends_with("-color")
            && !p.starts_with("--")
            && !matches!(
                p,
                "border-color" | "border-block-color" | "border-inline-color" | "scrollbar-color"
            ))
}

/// E107-M6: the value a declaration keeps, as CSSOM serialises it, or `None`
/// if the value is invalid for the property (the declaration is dropped).
/// Colours and `opacity` are validated here, other properties by
/// `starfish_style::declaration_valid` (E107-M7).
fn normalize_value(prop: &str, raw: &str) -> Option<String> {
    // E108-M3: a name that is not a property is dropped, as in browsers.
    if !starfish_style::serialize::known(prop) && !STYLE_PROPS.contains(&prop) {
        return None;
    }
    let lower = raw.to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "inherit" | "initial" | "unset" | "revert" | "revert-layer" | "revert-rule"
    ) {
        return Some(lower);
    }
    if lower.contains("var(") || prop.starts_with("--") {
        return Some(raw.to_string());
    }
    if is_color_prop(prop) {
        let color = starfish_css::serialize_specified_color(raw);
        // E214-M1: `row-rule-color` can be a list.
        if color.is_some() || !prop.contains("rule-") {
            return color;
        }
    }
    // E201-M3: as written: `1.0` is no line.
    if prop.starts_with("grid-") && starfish_style::declaration_valid(prop, raw) == Some(false) {
        return None;
    }
    // E227-M1
    if let Some(v) = starfish_style::anchor::specified(prop, raw) {
        return Some(v);
    }
    let functions;
    let raw = match starfish_css::has_anchor(raw) {
        true => {
            functions = starfish_css::replace_anchors(raw, &mut |f| Some(f.to_string()))?;
            &functions
        }
        false => raw,
    };
    // E109-M3: math functions as their specified value (`min(1px)` is `calc(1px)`).
    let math = starfish_css::serialize_specified_math(raw)?;
    // E156-M6
    let math = if prop == "unicode-range" { math } else { starfish_css::tidy_specified(prop, &math) };
    // E231-M4: a `url()` has its quotes.
    let quoted = matches!(prop, "background-image" | "content" | "list-style-image" | "src") && !lower.contains("image-set(");
    let math = if quoted { starfish_css::absolute_urls(&math, |u| Some(u.to_string())) } else { math };
    let raw = math.as_str();
    let lower = raw.to_ascii_lowercase();
    // E110-M5: a math function must have the property's type.
    let time = prop.ends_with("-delay") || prop.ends_with("-duration");
    let width = prop.starts_with("border") && prop.ends_with("-width") && prop != "border-image-width" || prop == "outline-width";
    let typed = |&(t, pct): &(&str, bool)| match () {
        _ if time => t == "time" && !pct,
        _ if width => t == "length" && !pct,
        _ => true,
    };
    if !starfish_css::math_types(raw).is_some_and(|ts| ts.iter().all(typed)) {
        return None;
    }
    if prop == "opacity" {
        let num = |s: &str| s.parse::<f32>().is_ok();
        // E109-M3: a math function of numbers or percentages only.
        const MATH: [&str; 4] = ["calc(", "min(", "max(", "clamp("];
        let math = MATH.iter().any(|f| lower.starts_with(f))
            && !MATH.iter().fold(lower.clone(), |s, f| s.replace(f, "(")).contains(|c: char| c.is_ascii_alphabetic());
        let ok = num(raw) || raw.strip_suffix('%').is_some_and(num) || math;
        return ok.then(|| raw.to_string());
    }
    // E107-M7: other properties are checked by the style crate's probe; an
    // undecidable one is kept.
    if starfish_style::declaration_valid(prop, raw) == Some(false) {
        return None;
    }
    if (prop == "box-shadow" || prop == "text-shadow") && lower != "none" {
        return Some(shadow_order(raw)); // E113-M2: text-shadow too
    }
    // E216-M2
    if let Some(v) = starfish_style::text_lines::specified(prop, raw) {
        return v;
    }
    // E149-M4
    if prop == "object-position" || ["gradient(", "image(", "image-set(", "cross-fade("].iter().any(|f| lower.contains(f)) {
        return Some(starfish_style::images_text(prop, raw));
    }
    if prop.starts_with("grid-") {
        if let Some(v) = starfish_style::specified_grid(prop, raw) {
            return Some(v); // E201-M3
        }
    }
    // E113-M2: canonical orders.
    let words = starfish_css::split_ws_top(&lower);
    match (prop, words.as_slice()) {
        // E215-M8
        ("object-fit", ["contain", "scale-down"] | ["scale-down", "contain"]) => return Some("scale-down".into()),
        ("object-fit", ["scale-down", "cover"]) => return Some("cover scale-down".into()),
        // E200-M2
        (_, ["first", "baseline"]) if prop.starts_with("align-") || prop.starts_with("justify-") => {
            return Some("baseline".into());
        }
        ("justify-items", [side @ ("left" | "right" | "center"), "legacy"]) => return Some(format!("legacy {side}")),
        ("mask-size" | "background-size", _) if !lower.contains(['(', '/']) => {
            let both = |l: &str| match *starfish_css::split_ws_top(l) {
                [one] if !matches!(one, "auto" | "cover" | "contain") => format!("{one} auto"),
                ["auto", "auto"] => "auto".into(),
                _ => l.trim().to_string(),
            };
            return Some(lower.split(',').map(both).collect::<Vec<_>>().join(", "));
        }
        ("counter-reset" | "counter-set" | "counter-increment", _) if lower != "none" && !raw.contains('(') => {
            let by = if prop == "counter-increment" { "1" } else { "0" };
            let words = starfish_css::split_ws_top(raw);
            let number = |w: &str| w.parse::<i32>().is_ok();
            let mut out = Vec::new();
            for (i, w) in words.iter().enumerate() {
                out.push(*w);
                if !number(w) && !words.get(i + 1).is_some_and(|n| number(n)) {
                    out.push(by);
                }
            }
            return Some(out.join(" "));
        }
        ("color-scheme", ["only", rest @ ..]) => return Some(format!("{} only", rest.join(" "))),
        ("text-wrap", _) => {
            let mode = words.iter().find(|w| matches!(**w, "wrap" | "nowrap")).copied().unwrap_or("wrap");
            let style = words.iter().find(|w| !matches!(**w, "wrap" | "nowrap" | "auto"));
            return Some(match (mode, style) {
                (_, None) => mode.to_string(),
                ("wrap", Some(s)) => s.to_string(),
                (m, Some(s)) => format!("{m} {s}"),
            });
        }
        _ => {}
    }
    // E141-M2: a number is canonical; so are the rows of `grid-template-areas`.
    if matches!(prop, "flex-grow" | "flex-shrink") {
        return Some(raw.trim().parse::<f32>().map_or_else(|_| raw.to_string(), |n| n.to_string()));
    }
    if prop == "grid-template-areas" && lower != "none" {
        let cell = |word: &str| {
            if word.chars().all(|c| c == '.') { ".".to_string() } else { word.to_string() }
        };
        let row = |c: starfish_css::Component| match c {
            starfish_css::Component::Str(s) => {
                let cells: Vec<_> = s.split_ascii_whitespace().map(cell).collect();
                Some(format!("\"{}\"", cells.join(" ")))
            }
            _ => None,
        };
        let rows: Option<Vec<_>> =
            starfish_css::parse_component_values(raw).into_iter().map(row).collect();
        return Some(rows?.join(" "));
    }
    // E113-M1: a gap of `0` is written `0px`; E116-M3: an outline width or
    // offset too.
    // E140-M8: and `letter-spacing`, `word-spacing`.
    let lengths = ["outline-width", "outline-offset", "letter-spacing", "word-spacing"];
    if prop.ends_with("gap") || lengths.contains(&prop) {
        let words = starfish_css::split_ws_top(raw).into_iter().map(|t| if t == "0" { "0px" } else { t });
        return Some(words.collect::<Vec<_>>().join(" "));
    }
    if let Some(v) = box_value(prop, raw) {
        return Some(v);
    }
    Some(raw.to_string())
}

/// E122-M2: a box property's value as CSSOM writes it: `0` is `0px`, a color
/// is canonical, a border line is width, style, color, and a `-block` /
/// `-inline` pair whose two values are the same is one.
fn box_value(prop: &str, raw: &str) -> Option<String> {
    const STYLES: [&str; 10] = [
        "none", "hidden", "dotted", "dashed", "solid", "double", "groove", "ridge", "inset",
        "outset",
    ];
    let logical = prop.contains("-block") || prop.contains("-inline");
    let edge = |p: &str| {
        p.is_empty()
            || [
                "-top",
                "-right",
                "-bottom",
                "-left",
                "-block",
                "-inline",
                "-block-start",
                "-block-end",
                "-inline-start",
                "-inline-end",
            ]
            .contains(&p)
    };
    let sized = ["width", "height", "inline-size", "block-size"]
        .iter()
        .any(|s| [*s, &format!("min-{s}"), &format!("max-{s}")].contains(&prop));
    let border = |end: &str| {
        prop.strip_prefix("border")
            .and_then(|p| p.strip_suffix(end))
            .is_some_and(edge)
    };
    let length = sized
        || ["padding", "margin", "inset"]
            .iter()
            .any(|b| prop.strip_prefix(b).is_some_and(edge))
        || matches!(prop, "top" | "right" | "bottom" | "left")
        || border("-width");
    let (color, line) = (border("-color"), border("") && prop != "border");
    if !(length || color || line || border("-style")) {
        return None;
    }
    let canonical =
        |t: &str| starfish_css::serialize_specified_color(t).unwrap_or_else(|| t.to_string());
    let mut words: Vec<String> = starfish_css::split_ws_top(raw)
        .into_iter()
        .map(|t| match () {
            _ if t == "0" && length => "0px".to_string(),
            _ if color => canonical(t),
            _ => t.to_string(),
        })
        .collect();
    if line && logical {
        let width = |t: &String| {
            let t = t.to_ascii_lowercase();
            matches!(t.as_str(), "thin" | "medium" | "thick")
                || t.starts_with(|c: char| c.is_ascii_digit() || c == '.')
                || ["calc(", "min(", "max(", "clamp("]
                    .iter()
                    .any(|f| t.starts_with(f))
        };
        let style = |t: &String| STYLES.contains(&t.to_ascii_lowercase().as_str());
        let (w, rest): (Vec<_>, Vec<_>) = words.into_iter().partition(width);
        let (s, c): (Vec<_>, Vec<_>) = rest.into_iter().partition(style);
        let w = w
            .into_iter()
            .map(|t| if t == "0" { "0px".to_string() } else { t });
        words = w.chain(s).chain(c.iter().map(|t| canonical(t))).collect();
    } else if logical && words.len() == 2 && words[0] == words[1] {
        words.pop();
    }
    Some(words.join(" "))
}

/// E110-M5: a `box-shadow` as CSSOM writes it: per shadow the color, the
/// lengths (`0` is `0px`), then `inset`.
fn shadow_order(raw: &str) -> String {
    let mut shadows = Vec::new();
    let (mut depth, mut from) = (0, 0);
    for (i, c) in raw.char_indices().chain([(raw.len(), ',')]) {
        match c {
            '(' => depth += 1,
            ')' => depth -= 1,
            ',' if depth == 0 => {
                let (mut color, mut lengths, mut inset) = (None, Vec::new(), false);
                for t in starfish_css::split_ws_top(&raw[from..i]) {
                    let lt = t.to_ascii_lowercase();
                    if lt == "inset" {
                        inset = true;
                    } else if lt == "0" {
                        lengths.push("0px".to_string());
                    } else if t.starts_with(|c: char| c.is_ascii_digit() || "+-.".contains(c))
                        || ["calc(", "min(", "max(", "clamp("].iter().any(|f| lt.starts_with(f))
                    {
                        lengths.push(t.to_string());
                    } else {
                        color = Some(t);
                    }
                }
                let parts = color.into_iter().map(str::to_string).chain(lengths).chain(inset.then(|| "inset".to_string()));
                shadows.push(parts.collect::<Vec<_>>().join(" "));
                from = i + 1;
            }
            _ => {}
        }
    }
    shadows.join(", ")
}

/// Parse the inline `style` text into declarations via the css declaration
/// parser (the `*{…}` trick), keeping source order. E107-M6: a later
/// declaration of a property replaces the earlier one; invalid values drop.
fn parse_decls(style: &str, kind: Kind) -> Vec<Decl> {
    let mut out: Vec<Decl> = Vec::new();
    for d in starfish_css::parse_declarations(style) {
        for (name, v) in longhands_of(d.name, d.value.raw, kind).iter() {
            put(&mut out, (name.clone(), v.clone(), d.important));
        }
    }
    out
}

/// E231-M4: whether `all` sets the property.
fn of_all(name: &str) -> bool {
    !name.starts_with("--") && !matches!(name, "direction" | "unicode-bidi")
}

/// E231-M4: whether `new` says what an `all` in `decls` says already.
fn said_by_all(decls: &[Decl], new: &Decl) -> bool {
    new.0 != "all" && of_all(&new.0) && decls.iter().any(|d| d.0 == "all" && (&d.1, d.2) == (&new.1, new.2))
}

/// E231-M4: `new` after `decls`, in place of what it overrides: one that is not important
/// does not replace one that is.
fn put(decls: &mut Vec<Decl>, new: Decl) {
    if !new.2 && decls.iter().any(|d| d.2 && (d.0 == new.0 || d.0 == "all" && of_all(&new.0))) {
        return;
    }
    let all = new.0 == "all";
    decls.retain(|d| d.0 != new.0 && !(all && of_all(&d.0) && (new.2 || !d.2)));
    if !said_by_all(decls, &new) {
        decls.push(new);
    }
}

type Longhands = std::rc::Rc<Vec<(String, String)>>;

/// What `name: raw` is kept as; nothing when it is not valid.
fn longhands_of(name: String, raw: String, kind: Kind) -> Longhands {
    /// E171-M3: a script that sets the properties of a style one by one has all of it read
    /// each time.
    const KEPT: usize = 4096;
    thread_local!(static KNOWN: RefCell<HashMap<(String, String, Kind), Longhands>> = RefCell::default());
    let key = (name, raw, kind);
    if let Some(known) = KNOWN.with_borrow(|k| k.get(&key).cloned()) {
        return known;
    }
    let (name, raw, _) = &key;
    let value = match name.as_str() {
        "font-weight" | "font-stretch" | "font-style" | "font-variation-settings"
        | "font-feature-settings" if kind == Kind::Font => starfish_css::font_descriptor(name, raw),
        "size" | "page-orientation" if kind == Kind::Page => page_descriptor(name, raw),
        name if !kind.takes(name) => None,
        name => normalize_value(name, raw),
    };
    let items = value.map_or(Vec::new(), |v| {
        // E108-M3: a shorthand is kept as its longhands, as browsers do.
        // shortcut: one with `var()` or a value not split here stays whole,
        // upgrade when every shorthand has a parser.
        match (!v.contains("var(")).then(|| shorthands::expand(name, &v)).flatten() {
            Some(longhands) => longhands.into_iter().map(|(n, v)| (n.to_string(), v)).collect(),
            None => vec![(name.clone(), v)],
        }
    });
    let items = Longhands::new(items);
    if raw.len() < 256 {
        KNOWN.with_borrow_mut(|k| {
            if k.len() >= KEPT {
                k.clear();
            }
            k.insert(key, items.clone());
        });
    }
    items
}

/// E107-M6: CSSOM serialisation of a declaration block: `name: value;` (plus
/// ` !important`) joined by single spaces.
/// E108-M3: longhands that make up a shorthand are written as it.
fn serialize_decls(decls: &[Decl]) -> String {
    let mut done = vec![false; decls.len()];
    let mut out = Vec::new();
    for (i, (n, v, imp)) in decls.iter().enumerate() {
        if done[i] {
            continue;
        }
        let mut written = (n.clone(), v.clone());
        for sh in shorthands::of(n) {
            let Some(at) = shorthand_at(decls, sh, Some(*imp)) else { continue };
            if at.iter().any(|&j| done[j]) || parted(decls, &at) {
                continue;
            }
            if let Some(text) = shorthands::specified(sh, &|l| get_decl(decls, l)).filter(|t| !t.is_empty()) {
                at.iter().for_each(|&j| done[j] = true);
                written = (sh.to_string(), text);
                break;
            }
        }
        let (mut n, v) = written;
        if n.starts_with("--") {
            n = starfish_css::escape_ident(&n); // E231-M4
        }
        out.push(if *imp { format!("{n}: {v} !important;") } else { format!("{n}: {v};") });
    }
    out.join(" ")
}

/// E231-M4: whether the longhands at `at` have one between them that is of the same side by
/// another name (`margin-top` and `margin-block-start`): a shorthand would change their order.
fn parted(decls: &[Decl], at: &[usize]) -> bool {
    let (Some(first), Some(last)) = (at.iter().min(), at.iter().max()) else { return false };
    (*first..*last).filter(|j| !at.contains(j)).any(|j| {
        side_group(&decls[j].0).is_some_and(|(group, kind)| {
            at.iter().any(|&k| side_group(&decls[k].0).is_some_and(|(g, l)| g == group && l != kind))
        })
    })
}

/// How a longhand names its side.
#[derive(PartialEq)]
enum By {
    Place,
    Block,
    Inline,
}

/// `margin-top` → `margin`, `Place`; `margin-block-start` → `margin`, `Block`.
fn side_group(name: &str) -> Option<(String, By)> {
    let logical = |w: &str| matches!(w, "block" | "inline" | "start" | "end");
    let physical = |w: &str| matches!(w, "top" | "right" | "bottom" | "left");
    let by = name.split('-').find(|w| logical(w) || physical(w)).map(|w| match w {
        "inline" => By::Inline,
        w if logical(w) => By::Block,
        _ => By::Place,
    })?;
    let rest: Vec<_> = name.split('-').filter(|w| !logical(w) && !physical(w)).collect();
    Some((if rest.is_empty() { "inset".into() } else { rest.join("-") }, by))
}

/// Where each longhand of shorthand `sh` is, if all are there (with
/// priority `imp`, when given).
fn shorthand_at(decls: &[Decl], sh: &str, imp: Option<bool>) -> Option<Vec<usize>> {
    let longhands = shorthands::longhands(sh)?;
    longhands
        .iter()
        .map(|l| decls.iter().position(|(n, _, i)| n == l && imp.is_none_or(|imp| *i == imp)))
        .collect()
}

fn get_decl(decls: &[Decl], prop: &str) -> String {
    decls.iter().find(|(n, _, _)| n == prop).map(|(_, v, _)| v.clone()).unwrap_or_default()
}

/// E107-M6: `CSS.supports(prop, value)` — whether `prop: value` would be kept.
/// shortcut: unknown properties count as supported (no property table here),
/// upgrade when `starfish_style` exposes its declaration check.
pub(crate) fn supports(prop: &str, value: &str) -> bool {
    let prop = prop_name(prop.trim());
    let decls = parse_decls(&format!("{prop}: {value}"), Kind::Style);
    sets_only(&decls, &prop)
}

/// Whether `decls` are `prop` (or its longhands), none important.
fn sets_only(decls: &[Decl], prop: &str) -> bool {
    let ours = |n: &str| n == prop || shorthands::longhands(prop).is_some_and(|l| l.contains(&n));
    !decls.is_empty() && decls.iter().all(|(n, _, imp)| !imp && ours(n))
}

/// A property's value out of `decls`.
fn get_prop(decls: &[Decl], prop: &str) -> String {
    // E231-M4: `all` has the value of what is not set after it.
    if let Some((_, all, _)) = decls.iter().find(|d| d.0 == "all" && !d.1.contains("var(")) {
        let others = || decls.iter().any(|d| d.0 != "all" && of_all(&d.0));
        let value = |p: &str| Some(get_decl(decls, p)).filter(|v| !v.is_empty()).unwrap_or_else(|| all.clone());
        return match shorthands::longhands(prop) {
            _ if prop == "all" => if others() { String::new() } else { all.clone() },
            _ if !of_all(prop) || !starfish_style::serialize::known(prop) => get_decl(decls, prop),
            Some(_) => shorthands::specified(prop, &|l| value(l)).unwrap_or_default(),
            None => value(prop),
        };
    }
    if let Some((_, v, _)) = decls.iter().find(|(n, _, _)| n == prop) {
        return v.clone();
    }
    // E108-M3: a shorthand from its longhands, all of one priority.
    let Some(at) = shorthand_at(decls, prop, None) else { return String::new() };
    if at.iter().any(|&j| decls[j].2 != decls[at[0]].2) {
        return String::new();
    }
    shorthands::specified(prop, &|l| get_decl(decls, l)).unwrap_or_default()
}

/// E107-M6: CSSOM "set a CSS declaration" — an empty value removes `prop`; an
/// invalid one changes nothing; otherwise `prop` is updated in place or
/// appended. Returns whether the block is to be written (for MutationObserver).
fn set_prop(decls: &mut Vec<Decl>, prop: &str, value: &str, important: bool, kind: Kind) -> bool {
    if value.trim().is_empty() {
        let before = decls.len();
        let longhands = shorthands::longhands(prop).unwrap_or(&[]);
        let all = prop == "all";
        decls.retain(|(n, _, _)| n != prop && !longhands.contains(&n.as_str()) && !(all && of_all(n)));
        return decls.len() != before;
    }
    // Parse `prop: value` alone so `red; x: y` or `red !important` fail.
    let parsed = parse_decls(&format!("{prop}: {value}"), kind);
    if !sets_only(&parsed, prop) {
        return false;
    }
    let mut changed = false;
    for (name, v, _) in parsed {
        let new = (name, v, important);
        let at = decls.iter().position(|(n, _, _)| *n == new.0);
        // E231-M4: it would not count where one that names the side in the other way is later.
        let late = at.zip(side_group(&new.0)).is_some_and(|(i, (group, by))| {
            let other = |(g, b)| g == group && (b == By::Place) != (by == By::Place);
            decls[i + 1..].iter().any(|d| side_group(&d.0).is_some_and(other))
        });
        match at {
            Some(i) if late => {
                decls.remove(i);
                decls.push(new);
            }
            Some(i) if decls[i] == new && new.0 != "all" => continue, // E153-M8: nothing is written, as in browsers
            Some(i) if said_by_all(decls, &new) => drop(decls.remove(i)),
            None if said_by_all(decls, &new) => continue,
            _ if new.0 == "all" => {
                decls.retain(|d| !of_all(&d.0));
                decls.push(new);
            }
            Some(i) => decls[i] = new,
            None => decls.push(new),
        }
        changed = true;
    }
    changed
}

/// E231-M5: an error when there are not `n` arguments.
fn needed(args: &[JsValue], n: usize, name: &str) -> JsResult<()> {
    if args.len() >= n {
        return Ok(());
    }
    let m = format!("Failed to execute '{name}' on 'CSSStyleDeclaration': {n} argument(s) required, but only {} present.", args.len());
    Err(JsNativeError::typ().with_message(m).into())
}

fn arg_str(args: &[JsValue], i: usize, ctx: &mut Context) -> JsResult<String> {
    match args.get(i) {
        Some(v) => Ok(v.to_string(ctx)?.to_std_string_escaped()),
        None => Ok(String::new()),
    }
}

/// A `[LegacyNullToEmptyString]` argument (`null` → `""`).
fn arg_css(args: &[JsValue], i: usize, ctx: &mut Context) -> JsResult<String> {
    match args.get(i) {
        Some(v) if v.is_null() => Ok(String::new()),
        _ => arg_str(args, i, ctx),
    }
}

/// E107-M6: a `CSSStyleDeclaration`: of an element's `style` attribute, or
/// (E108-M3) of a CSS rule.
#[derive(Trace, Finalize, JsData)]
pub(crate) struct StyleDecl {
    back: Back,
}

/// E231-M4: what a declaration block is of, by the `type` of its rule.
#[derive(Trace, Finalize, Clone, Copy, PartialEq, Eq, Hash)]
#[boa_gc(unsafe_empty_trace)]
pub(crate) enum Kind {
    Style,
    /// An `@font-face` (E152-M4).
    Font,
    Page,
    Keyframe,
    /// An `@counter-style`.
    Counter,
}

impl Kind {
    pub(crate) fn of(rule: Option<f64>) -> Kind {
        match rule {
            Some(5.0) => Kind::Font,
            Some(6.0) => Kind::Page,
            Some(8.0) => Kind::Keyframe,
            Some(11.0) => Kind::Counter,
            _ => Kind::Style,
        }
    }

    /// Whether the property `name` can be in it.
    fn takes(self, name: &str) -> bool {
        // css-page-3, appendix A: the properties of the page context.
        const PAGE: [&str; 12] = [
            "margin", "padding", "border", "background", "font", "outline", "color", "line-height", "width",
            "height", "visibility", "--",
        ];
        match self {
            Kind::Page => {
                let name = name.strip_prefix("min-").or(name.strip_prefix("max-")).unwrap_or(name);
                PAGE.iter().any(|p| name.starts_with(p))
            }
            // css-animations-1 §3
            Kind::Keyframe => {
                !name.starts_with("animation") || matches!(name, "animation-timing-function" | "animation-composition")
            }
            Kind::Font | Kind::Counter => true,
            Kind::Style => !matches!(
                name,
                "additive-symbols" | "ascent-override" | "base-palette" | "descent-override" | "fallback" | "font-display"
                    | "inherits" | "initial-value" | "line-gap-override" | "negative" | "override-colors" | "pad"
                    | "page-orientation" | "prefix" | "range" | "size" | "size-adjust" | "speak-as" | "src" | "suffix"
                    | "symbols" | "syntax" | "system" | "unicode-range"
            ),
        }
    }
}

/// E231-M4: `size` and `page-orientation` of an `@page` (css-page-3 §7).
fn page_descriptor(name: &str, raw: &str) -> Option<String> {
    let lower = raw.trim().to_ascii_lowercase();
    let words = starfish_css::split_ws_top(&lower);
    if name == "page-orientation" {
        return matches!(&*lower, "upright" | "rotate-left" | "rotate-right").then_some(lower);
    }
    let side = |w: &str| matches!(w, "portrait" | "landscape");
    let paper = |w: &str| matches!(w, "a5" | "a4" | "a3" | "b5" | "b4" | "jis-b5" | "jis-b4" | "letter" | "legal" | "ledger");
    let length = |w: &str| {
        !w.starts_with('-') && !w.ends_with('%') && starfish_style::declaration_valid("padding-left", w) == Some(true)
    };
    match *words {
        ["auto"] => Some(lower),
        [a] if side(a) || paper(a) || length(a) => Some(lower),
        [a, b] if paper(a) && side(b) || length(a) && length(b) => Some(format!("{a} {b}")),
        [a, b] if side(a) && paper(b) => Some(format!("{b} {a}")),
        _ => None,
    }
}

#[derive(Trace, Finalize, Clone)]
enum Back {
    Attr(NodeHandle),
    /// A rule's object: its `_text` is the declarations, its `_changed()` is
    /// called when they change.
    Rule(JsObject, Kind),
}

impl Back {
    fn kind(&self) -> Kind {
        match self {
            Back::Rule(_, kind) => *kind,
            Back::Attr(_) => Kind::Style,
        }
    }
}

impl Class for StyleDecl {
    const NAME: &'static str = "CSSStyleProperties"; // (E231-M5: computed.js makes the other)
    const LENGTH: usize = 0;

    fn data_constructor(_t: &JsValue, _a: &[JsValue], _c: &mut Context) -> JsResult<Self> {
        Err(JsNativeError::typ()
            .with_message("Illegal constructor")
            .into())
    }

    fn init(class: &mut ClassBuilder<'_>) -> JsResult<()> {
        super::method(class, "setProperty", 2, set_property);
        super::method(class, "getPropertyValue", 1, get_property_value);
        super::method(class, "removeProperty", 1, remove_property);
        super::method(class, "getPropertyPriority", 1, get_property_priority);
        super::method(class, "item", 1, item);
        super::accessor(class, "cssText", get_css_text, Some(set_css_text));
        super::accessor(class, "length", get_length, None);
        let realm = class.context().realm().clone();
        for &kebab in STYLE_PROPS {
            let getter = NativeFunction::from_copy_closure(move |this, _a, ctx| {
                let decls = read(&back(this)?, ctx)?;
                Ok(JsString::from(get_prop(&decls, &prop_name(kebab))).into())
            })
            .to_js_function(&realm);
            let setter = NativeFunction::from_copy_closure(move |this, args, ctx| {
                let b = back(this)?;
                let v = arg_css(args, 0, ctx)?;
                let mut decls = read(&b, ctx)?;
                if set_prop(&mut decls, &prop_name(kebab), &v, false, b.kind()) {
                    write(&b, &decls, ctx)?;
                }
                Ok(JsValue::undefined())
            })
            .to_js_function(&realm);
            let camel = if kebab == "float" { "cssFloat".to_string() } else { camel_case(kebab) };
            let mut names = vec![kebab.to_string(), camel];
            let webkit = kebab.strip_prefix("-webkit-");
            if let Some(n) = webkit.or(Some(kebab).filter(|k| starfish_css::PREFIXED.contains(k))) {
                names.extend([format!("-webkit-{n}"), camel_case(&format!("webkit-{n}")), camel_case(&format!("-webkit-{n}"))]);
            }
            names.sort();
            names.dedup();
            for name in names {
                class.accessor(
                    JsString::from(name.as_str()),
                    Some(getter.clone()),
                    Some(setter.clone()),
                    Attribute::all(),
                );
            }
        }
        Ok(())
    }
}

/// `background-color` → `backgroundColor`.
fn camel_case(kebab: &str) -> String {
    let mut out = String::new();
    let mut up = false;
    for c in kebab.chars() {
        if c == '-' {
            up = true;
        } else if up {
            out.push(c.to_ascii_uppercase());
            up = false;
        } else {
            out.push(c);
        }
    }
    out
}

fn back(this: &JsValue) -> JsResult<Back> {
    this.as_object()
        .and_then(|o| o.downcast_ref::<StyleDecl>().map(|d| d.back.clone()))
        .ok_or_else(|| {
            JsNativeError::typ()
                .with_message("not a CSSStyleDeclaration")
                .into()
        })
}

/// The declarations as they are now.
fn read(b: &Back, ctx: &mut Context) -> JsResult<Vec<Decl>> {
    Ok(match b {
        Back::Attr(h) => {
            let doc = h.shared.borrow();
            let text = doc.get_attribute(h.id, "style").unwrap_or("");
            let known = LAST.with_borrow(|(of, decls)| (of == text).then(|| decls.clone()));
            known.unwrap_or_else(|| parse_decls(text, Kind::Style))
        }
        Back::Rule(o, kind) => {
            parse_decls(&o.get(js_string!("_text"), ctx)?.to_string(ctx)?.to_std_string_escaped(), *kind)
        }
    })
}

/// Store `decls`: the attribute stays (possibly empty) once the block
/// mutates; a rule tells its sheet.
fn write(b: &Back, decls: &[Decl], ctx: &mut Context) -> JsResult<()> {
    let text = serialize_decls(decls);
    if matches!(b, Back::Attr(_)) {
        LAST.set((text.clone(), decls.to_vec()));
    }
    write_text(b, &text, ctx)
}

thread_local! {
    /// E171-M3: the `style` attribute written last, and its declarations.
    static LAST: RefCell<(String, Vec<Decl>)> = RefCell::default();
}

fn write_text(b: &Back, text: &str, ctx: &mut Context) -> JsResult<()> {
    match b {
        Back::Attr(h) => {
            h.shared.borrow_mut().set_attribute(h.id, "style", text);
            super::observer::record_attribute(ctx, h.id, "style");
        }
        Back::Rule(o, _) => {
            o.set(js_string!("_text"), JsString::from(text), false, ctx)?;
            let changed = o.get(js_string!("_changed"), ctx)?;
            if let Some(f) = changed.as_callable() {
                f.call(&o.clone().into(), &[], ctx)?;
            }
        }
    }
    Ok(())
}

/// `setProperty(name, value, priority = "")`: a priority other than `""` /
/// `important` is ignored, as is an invalid value.
fn set_property(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let b = back(this)?;
    needed(args, 2, "setProperty")?;
    let name = prop_name(&arg_str(args, 0, ctx)?);
    let value = arg_css(args, 1, ctx)?;
    let important = match args.get(2) {
        Some(p) if !p.is_null_or_undefined() => {
            match p
                .to_string(ctx)?
                .to_std_string_escaped()
                .to_ascii_lowercase()
                .as_str()
            {
                "" => false,
                "important" => true,
                _ => return Ok(JsValue::undefined()),
            }
        }
        _ => false,
    };
    let mut decls = read(&b, ctx)?;
    if set_prop(&mut decls, &name, &value, important, b.kind()) {
        write(&b, &decls, ctx)?;
    }
    Ok(JsValue::undefined())
}

fn get_property_value(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let b = back(this)?;
    needed(args, 1, "getPropertyValue")?;
    let decls = read(&b, ctx)?;
    let name = prop_name(&arg_str(args, 0, ctx)?);
    Ok(JsString::from(get_prop(&decls, &name)).into())
}

/// `removeProperty(name)`: returns the old value; no mutation record when
/// the property was not set.
fn remove_property(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let b = back(this)?;
    needed(args, 1, "removeProperty")?;
    let name = prop_name(&arg_str(args, 0, ctx)?);
    let mut decls = read(&b, ctx)?;
    let old = get_prop(&decls, &name);
    if set_prop(&mut decls, &name, "", false, b.kind()) {
        write(&b, &decls, ctx)?;
    }
    Ok(JsString::from(old).into())
}

fn get_property_priority(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let b = back(this)?;
    needed(args, 1, "getPropertyPriority")?;
    let decls = read(&b, ctx)?;
    let name = prop_name(&arg_str(args, 0, ctx)?);
    // E108-M3: a shorthand is important when all its longhands are.
    let important = match shorthand_at(&decls, &name, None) {
        Some(at) => at.iter().all(|&j| decls[j].2),
        None => decls.iter().any(|(n, _, imp)| *n == name && *imp),
    };
    Ok(JsString::from(if important { "important" } else { "" }).into())
}

/// `item(i)`: the i-th declared property name, `""` past the end.
fn item(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let b = back(this)?;
    needed(args, 1, "item")?;
    let decls = read(&b, ctx)?;
    let i = args
        .first()
        .map(|v| v.to_number(ctx))
        .transpose()?
        .unwrap_or(0.0);
    let name = if i >= 0.0 {
        decls.get(i as usize).map(|d| d.0.clone())
    } else {
        None
    };
    Ok(JsString::from(name.unwrap_or_default()).into())
}

fn get_length(this: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let n = read(&back(this)?, ctx)?.len();
    Ok(JsValue::from(n as u32))
}

fn get_css_text(this: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let text = serialize_decls(&read(&back(this)?, ctx)?);
    Ok(JsString::from(text).into())
}

/// `cssText = …`: reparse and store the serialisation.
fn set_css_text(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let b = back(this)?;
    let text = serialize_decls(&parse_decls(&arg_css(args, 0, ctx)?, b.kind()));
    write_text(&b, &text, ctx)?;
    Ok(JsValue::undefined())
}

/// Build the `el.style` object: a `CSSStyleDeclaration` over `h`'s attribute.
pub(crate) fn style_object(h: NodeHandle, ctx: &mut Context) -> JsResult<JsValue> {
    Ok(StyleDecl::from_data(StyleDecl { back: Back::Attr(h) }, ctx)?.into())
}

/// E108-M3: a `CSSStyleDeclaration` over rule object `rule` (see [`Back`]).
pub(crate) fn rule_style(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let Some(rule) = args.first().and_then(JsValue::as_object) else {
        return Err(JsNativeError::typ().with_message("not a rule").into());
    };
    let kind = Kind::of(rule.get(js_string!("type"), ctx)?.as_number());
    Ok(StyleDecl::from_data(StyleDecl { back: Back::Rule(rule, kind) }, ctx)?.into())
}

/// E227-M4: those of `text` that a `@position-try` takes.
pub(crate) fn position_try(text: &str) -> String {
    let mut decls = parse_decls(text, Kind::Style);
    decls.retain(|d| !d.2 && starfish_css::in_position_try(&d.0));
    serialize_decls(&decls)
}

/// E108-M3: declarations `text` as a declaration block keeps them.
pub(crate) fn normalize_block(text: &str, kind: Kind) -> String {
    serialize_decls(&parse_decls(text, kind))
}
