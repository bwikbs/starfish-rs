//! `element.style` and `element.classList` host objects. `style` is a
//! `CSSStyleDeclaration` (E107-M6: a registered class whose prototype carries
//! the methods and property accessors) over the element's `style` attribute;
//! `classList` is built fresh per access. Both read/write the attribute string
//! each call (no live CSSOM / DOMTokenList). Writing `style` is what the
//! cascade's inline-style hook (E4-M2 §6) renders.

use boa_engine::class::{Class, ClassBuilder};
use boa_engine::property::Attribute;
use boa_engine::{
    Context, Finalize, JsData, JsNativeError, JsResult, JsString, JsValue,
    NativeFunction, Trace,
};
use starfish_css::property_name as prop_name;
use starfish_dom::Document;

use super::NodeHandle;

/// E107-M6: the CSS properties exposed as `style` accessors, under their kebab-case
/// name and its camelCase form (`float` also as `cssFloat`); those of
/// `starfish_css::PREFIXED` also with the prefix.
// The ones the cascade does not know are there for scripts that keep a value in
// them or look whether they exist.
const STYLE_PROPS: &[&str] = &[
    "-webkit-box-align", "-webkit-box-direction", "-webkit-box-flex", "-webkit-box-orient",
    "-webkit-box-pack", "-webkit-font-smoothing", "-webkit-line-clamp",
    "-webkit-tap-highlight-color", "-webkit-text-fill-color", "-webkit-text-stroke",
    "-webkit-text-stroke-color", "-webkit-text-stroke-width", "-webkit-user-drag",
    "accent-color", "align-content", "align-items", "align-self", "all", "anchor-name",
    "animation", "animation-composition", "animation-delay", "animation-direction",
    "animation-duration", "animation-fill-mode", "animation-iteration-count", "animation-name",
    "animation-play-state", "animation-timing-function", "appearance", "aspect-ratio",
    "backdrop-filter", "backface-visibility", "background", "background-attachment",
    "background-blend-mode", "background-clip", "background-color", "background-image",
    "background-origin", "background-position", "background-position-x",
    "background-position-y", "background-repeat", "background-size", "block-size", "border",
    "border-block", "border-block-color", "border-block-end", "border-block-end-color",
    "border-block-end-style", "border-block-end-width", "border-block-start",
    "border-block-start-color", "border-block-start-style", "border-block-start-width",
    "border-block-style", "border-block-width", "border-bottom", "border-bottom-color",
    "border-bottom-left-radius", "border-bottom-right-radius", "border-bottom-style",
    "border-bottom-width", "border-collapse", "border-color", "border-end-end-radius",
    "border-end-start-radius", "border-image", "border-image-outset", "border-image-repeat",
    "border-image-slice", "border-image-source", "border-image-width", "border-inline",
    "border-inline-color", "border-inline-end", "border-inline-end-color",
    "border-inline-end-style", "border-inline-end-width", "border-inline-start",
    "border-inline-start-color", "border-inline-start-style", "border-inline-start-width",
    "border-inline-style", "border-inline-width", "border-left", "border-left-color",
    "border-left-style", "border-left-width", "border-radius", "border-right",
    "border-right-color", "border-right-style", "border-right-width", "border-spacing",
    "border-start-end-radius", "border-start-start-radius", "border-style", "border-top",
    "border-top-color", "border-top-left-radius", "border-top-right-radius", "border-top-style",
    "border-top-width", "border-width", "bottom", "box-shadow", "box-sizing", "break-after",
    "break-before", "break-inside", "caption-side", "caret-color", "clear", "clip", "clip-path",
    "clip-rule", "color", "color-scheme", "column-count", "column-fill", "column-gap",
    "column-rule", "column-rule-color", "column-rule-style", "column-rule-width", "column-span",
    "column-width", "columns", "contain", "contain-intrinsic-block-size",
    "contain-intrinsic-height", "contain-intrinsic-inline-size", "contain-intrinsic-size",
    "contain-intrinsic-width", "container", "container-name", "container-type", "content",
    "content-visibility", "counter-increment", "counter-reset", "counter-set", "cursor",
    "direction", "display", "dominant-baseline", "empty-cells", "field-sizing", "fill",
    "fill-opacity", "fill-rule", "filter", "flex", "flex-basis", "flex-direction", "flex-flow",
    "flex-grow", "flex-shrink", "flex-wrap", "float", "font", "font-family",
    "font-feature-settings", "font-kerning", "font-optical-sizing", "font-palette", "font-size",
    "font-size-adjust", "font-stretch", "font-style", "font-synthesis", "font-variant",
    "font-variant-alternates", "font-variant-caps", "font-variant-east-asian",
    "font-variant-ligatures", "font-variant-numeric", "font-variant-position",
    "font-variation-settings", "font-weight", "forced-color-adjust", "gap", "grid", "grid-area",
    "grid-auto-columns", "grid-auto-flow", "grid-auto-rows", "grid-column", "grid-column-end",
    "grid-column-gap", "grid-column-start", "grid-gap", "grid-row", "grid-row-end",
    "grid-row-gap", "grid-row-start", "grid-template", "grid-template-areas",
    "grid-template-columns", "grid-template-rows", "hanging-punctuation", "height",
    "hyphenate-character", "hyphens", "image-orientation", "image-rendering", "initial-letter", "inline-size",
    "inset", "inset-block", "inset-block-end", "inset-block-start", "inset-inline",
    "inset-inline-end", "inset-inline-start", "interpolate-size", "isolation",
    "justify-content", "justify-items", "justify-self", "left", "letter-spacing", "line-break",
    "line-clamp", "line-height", "list-style", "list-style-image", "list-style-position",
    "list-style-type", "margin", "margin-block", "margin-block-end", "margin-block-start",
    "margin-bottom", "margin-inline", "margin-inline-end", "margin-inline-start", "margin-left",
    "margin-right", "margin-top", "marker", "marker-end", "marker-mid", "marker-start", "mask",
    "mask-clip", "mask-composite", "mask-image", "mask-mode", "mask-origin", "mask-position",
    "mask-repeat", "mask-size", "math-style", "max-block-size", "max-height", "max-inline-size",
    "max-width", "min-block-size", "min-height", "min-inline-size", "min-width",
    "mix-blend-mode", "object-fit", "object-position", "object-view-box", "offset",
    "offset-anchor", "offset-distance", "offset-path", "offset-rotate", "opacity", "order",
    "orphans", "outline", "outline-color", "outline-offset", "outline-style", "outline-width",
    "overflow", "overflow-block", "overflow-inline", "overflow-wrap", "overflow-x",
    "overflow-y", "overscroll-behavior", "overscroll-behavior-block",
    "overscroll-behavior-inline", "overscroll-behavior-x", "overscroll-behavior-y", "padding",
    "padding-block", "padding-block-end", "padding-block-start", "padding-bottom",
    "padding-inline", "padding-inline-end", "padding-inline-start", "padding-left",
    "padding-right", "padding-top", "page", "page-break-after", "page-break-before",
    "page-break-inside", "paint-order", "perspective", "perspective-origin", "place-content",
    "place-items", "place-self", "pointer-events", "position", "position-anchor",
    "position-area", "position-try", "position-try-fallbacks", "quotes", "resize", "right",
    "rotate", "row-gap", "scale", "scroll-behavior", "scroll-margin", "scroll-margin-block",
    "scroll-margin-block-end", "scroll-margin-block-start", "scroll-margin-bottom",
    "scroll-margin-inline", "scroll-margin-inline-end", "scroll-margin-inline-start",
    "scroll-margin-left", "scroll-margin-right", "scroll-margin-top", "scroll-padding",
    "scroll-padding-block", "scroll-padding-block-end", "scroll-padding-block-start",
    "scroll-padding-bottom", "scroll-padding-inline", "scroll-padding-inline-end",
    "scroll-padding-inline-start", "scroll-padding-left", "scroll-padding-right",
    "scroll-padding-top", "scroll-snap-align", "scroll-snap-stop", "scroll-snap-type",
    "scrollbar-color", "scrollbar-gutter", "scrollbar-width", "shape-margin", "shape-outside",
    "shape-rendering", "size", "speak", "stop-color", "stop-opacity", "stroke",
    "stroke-dasharray", "stroke-dashoffset", "stroke-linecap", "stroke-linejoin",
    "stroke-miterlimit", "stroke-opacity", "stroke-width", "tab-size", "table-layout",
    "text-align", "text-align-last", "text-anchor", "text-decoration", "text-decoration-color",
    "text-decoration-line", "text-decoration-style", "text-decoration-thickness",
    "text-emphasis", "text-emphasis-color", "text-emphasis-position", "text-emphasis-style",
    "text-indent", "text-justify", "text-orientation", "text-overflow", "text-shadow",
    "text-size-adjust", "text-spacing-trim", "text-transform", "text-underline-offset",
    "text-underline-position", "text-wrap", "text-wrap-mode", "text-wrap-style", "top",
    "touch-action", "transform", "transform-origin", "transform-style", "transition",
    "transition-behavior", "transition-delay", "transition-duration", "transition-property",
    "transition-timing-function", "translate", "unicode-bidi", "user-select", "vector-effect",
    "vertical-align", "view-transition-name", "visibility", "white-space",
    "white-space-collapse", "widows", "width", "will-change", "word-break", "word-spacing",
    "word-wrap", "writing-mode", "z-index", "zoom",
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
    let lower = raw.to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "inherit" | "initial" | "unset" | "revert" | "revert-layer"
    ) {
        return Some(lower);
    }
    if lower.contains("var(") || prop.starts_with("--") {
        return Some(raw.to_string());
    }
    if is_color_prop(prop) {
        return starfish_css::serialize_specified_color(raw);
    }
    if prop == "opacity" {
        let num = |s: &str| s.parse::<f32>().is_ok();
        let ok = num(raw) || raw.strip_suffix('%').is_some_and(num) || lower.starts_with("calc(");
        return ok.then(|| raw.to_string());
    }
    // E107-M7: other properties are checked by the style crate's probe; an
    // undecidable one is kept.
    if starfish_style::declaration_valid(prop, raw) == Some(false) {
        return None;
    }
    Some(raw.to_string())
}

/// Parse the inline `style` text into declarations via the css declaration
/// parser (the `*{…}` trick), keeping source order. E107-M6: a later
/// declaration of a property replaces the earlier one; invalid values drop.
fn parse_decls(style: &str) -> Vec<Decl> {
    let sheet = starfish_css::parse_stylesheet(&format!("*{{{style}}}"));
    let mut out: Vec<Decl> = Vec::new();
    for d in sheet.rules.into_iter().flat_map(|r| r.declarations) {
        if let Some(v) = normalize_value(&d.name, &d.value.raw) {
            out.retain(|(n, _, _)| *n != d.name);
            out.push((d.name, v, d.important));
        }
    }
    out
}

/// E107-M6: CSSOM serialisation of a declaration block: `name: value;` (plus
/// ` !important`) joined by single spaces.
fn serialize_decls(decls: &[Decl]) -> String {
    decls
        .iter()
        .map(|(n, v, imp)| {
            if *imp {
                format!("{n}: {v} !important;")
            } else {
                format!("{n}: {v};")
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// E107-M6: `CSS.supports(prop, value)` — whether `prop: value` would be kept.
/// shortcut: unknown properties count as supported (no property table here),
/// upgrade when `starfish_style` exposes its declaration check.
pub(crate) fn supports(prop: &str, value: &str) -> bool {
    let prop = prop_name(prop.trim());
    let decls = parse_decls(&format!("{prop}: {value}"));
    matches!(decls.as_slice(), [(n, _, false)] if *n == prop)
}

fn decls_of(doc: &Document, h: &NodeHandle) -> Vec<Decl> {
    parse_decls(doc.get_attribute(h.id, "style").unwrap_or(""))
}

/// Read a single property's value out of the element's `style` attribute.
fn get_prop(doc: &Document, h: &NodeHandle, prop: &str) -> String {
    decls_of(doc, h)
        .into_iter()
        .find(|(n, _, _)| n == prop)
        .map(|(_, v, _)| v)
        .unwrap_or_default()
}

/// E107-M6: CSSOM "set a CSS declaration" — an empty value removes `prop`; an
/// invalid one changes nothing; otherwise `prop` is updated in place or
/// appended. Returns whether the attribute changed (for MutationObserver).
fn set_prop(doc: &mut Document, h: &NodeHandle, prop: &str, value: &str, important: bool) -> bool {
    let mut decls = decls_of(doc, h);
    if value.trim().is_empty() {
        let before = decls.len();
        decls.retain(|(n, _, _)| n != prop);
        if decls.len() == before {
            return false;
        }
    } else {
        // Parse `prop: value` alone so `red; x: y` or `red !important` fail.
        let parsed = parse_decls(&format!("{prop}: {value}"));
        let Some((_, v, false)) = parsed.into_iter().next() else {
            return false;
        };
        match decls.iter_mut().find(|(n, _, _)| n == prop) {
            Some(d) => *d = (prop.to_string(), v, important),
            None => decls.push((prop.to_string(), v, important)),
        }
    }
    // The attribute stays (possibly empty) once the declaration block mutates.
    doc.set_attribute(h.id, "style", &serialize_decls(&decls));
    true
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

/// E107-M6: the `CSSStyleDeclaration` of an element's `style` attribute.
#[derive(Trace, Finalize, JsData)]
pub(crate) struct StyleDecl {
    h: NodeHandle,
}

impl Class for StyleDecl {
    const NAME: &'static str = "CSSStyleDeclaration";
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
            let getter = NativeFunction::from_copy_closure(move |this, _a, _ctx| {
                let h = decl_handle(this)?;
                let v = get_prop(&h.shared.borrow(), &h, &prop_name(kebab));
                Ok(JsString::from(v).into())
            })
            .to_js_function(&realm);
            let setter = NativeFunction::from_copy_closure(move |this, args, ctx| {
                let h = decl_handle(this)?;
                let v = arg_css(args, 0, ctx)?;
                if set_prop(&mut h.shared.borrow_mut(), &h, &prop_name(kebab), &v, false) {
                    super::observer::record_attribute(ctx, h.id, "style");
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

fn decl_handle(this: &JsValue) -> JsResult<NodeHandle> {
    this.as_object()
        .and_then(|o| o.downcast_ref::<StyleDecl>().map(|d| d.h.clone()))
        .ok_or_else(|| {
            JsNativeError::typ()
                .with_message("not a CSSStyleDeclaration")
                .into()
        })
}

/// `setProperty(name, value, priority = "")`: a priority other than `""` /
/// `important` is ignored, as is an invalid value.
fn set_property(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let h = decl_handle(this)?;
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
    if set_prop(&mut h.shared.borrow_mut(), &h, &name, &value, important) {
        super::observer::record_attribute(ctx, h.id, "style");
    }
    Ok(JsValue::undefined())
}

fn get_property_value(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let h = decl_handle(this)?;
    let name = prop_name(&arg_str(args, 0, ctx)?);
    let v = get_prop(&h.shared.borrow(), &h, &name);
    Ok(JsString::from(v).into())
}

/// `removeProperty(name)`: returns the old value; no mutation record when
/// the property was not set.
fn remove_property(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let h = decl_handle(this)?;
    let name = prop_name(&arg_str(args, 0, ctx)?);
    let old = get_prop(&h.shared.borrow(), &h, &name);
    if set_prop(&mut h.shared.borrow_mut(), &h, &name, "", false) {
        super::observer::record_attribute(ctx, h.id, "style");
    }
    Ok(JsString::from(old).into())
}

fn get_property_priority(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let h = decl_handle(this)?;
    let name = prop_name(&arg_str(args, 0, ctx)?);
    let important = decls_of(&h.shared.borrow(), &h)
        .iter()
        .any(|(n, _, imp)| *n == name && *imp);
    Ok(JsString::from(if important { "important" } else { "" }).into())
}

/// `item(i)`: the i-th declared property name, `""` past the end.
fn item(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let h = decl_handle(this)?;
    let i = args
        .first()
        .map(|v| v.to_number(ctx))
        .transpose()?
        .unwrap_or(0.0);
    let decls = decls_of(&h.shared.borrow(), &h);
    let name = if i >= 0.0 {
        decls.get(i as usize).map(|d| d.0.clone())
    } else {
        None
    };
    Ok(JsString::from(name.unwrap_or_default()).into())
}

fn get_length(this: &JsValue, _a: &[JsValue], _ctx: &mut Context) -> JsResult<JsValue> {
    let h = decl_handle(this)?;
    let n = decls_of(&h.shared.borrow(), &h).len();
    Ok(JsValue::from(n as u32))
}

fn get_css_text(this: &JsValue, _a: &[JsValue], _ctx: &mut Context) -> JsResult<JsValue> {
    let h = decl_handle(this)?;
    let text = serialize_decls(&decls_of(&h.shared.borrow(), &h));
    Ok(JsString::from(text).into())
}

/// `cssText = …`: reparse and store the serialisation (the attribute stays,
/// possibly empty).
fn set_css_text(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let h = decl_handle(this)?;
    let text = serialize_decls(&parse_decls(&arg_css(args, 0, ctx)?));
    h.shared.borrow_mut().set_attribute(h.id, "style", &text);
    super::observer::record_attribute(ctx, h.id, "style");
    Ok(JsValue::undefined())
}

/// Build the `el.style` object: a `CSSStyleDeclaration` over `h`'s attribute.
pub(crate) fn style_object(h: NodeHandle, ctx: &mut Context) -> JsResult<JsValue> {
    Ok(StyleDecl::from_data(StyleDecl { h }, ctx)?.into())
}
