//! `element.style` and `element.classList` host objects. `style` is a
//! `CSSStyleDeclaration` (E107-M6: a registered class whose prototype carries
//! the methods and property accessors) over the element's `style` attribute;
//! `classList` is built fresh per access. Both read/write the attribute string
//! each call (no live CSSOM / DOMTokenList). Writing `style` is what the
//! cascade's inline-style hook (E4-M2 §6) renders.

use boa_engine::class::{Class, ClassBuilder};
use boa_engine::object::{FunctionObjectBuilder, ObjectInitializer};
use boa_engine::property::Attribute;
use boa_engine::{
    js_string, Context, Finalize, JsData, JsNativeError, JsResult, JsString, JsValue,
    NativeFunction, Trace,
};
use starfish_dom::Document;

use super::NodeHandle;

/// E107-M6: CSS properties exposed as `style` accessors, under their
/// kebab-case name and its camelCase form (`float` also as `cssFloat`).
/// Unlisted properties still work via `setProperty` / `cssText`.
const STYLE_PROPS: &[&str] = &[
    "color",
    "background",
    "background-color",
    "background-image",
    "background-position",
    "background-size",
    "background-repeat",
    "width",
    "height",
    "min-width",
    "min-height",
    "max-width",
    "max-height",
    "display",
    "position",
    "top",
    "right",
    "bottom",
    "left",
    "z-index",
    "float",
    "clear",
    "margin",
    "margin-top",
    "margin-right",
    "margin-bottom",
    "margin-left",
    "padding",
    "padding-top",
    "padding-right",
    "padding-bottom",
    "padding-left",
    "border",
    "border-color",
    "border-width",
    "border-style",
    "border-radius",
    "border-top",
    "border-right",
    "border-bottom",
    "border-left",
    "border-top-color",
    "border-right-color",
    "border-bottom-color",
    "border-left-color",
    "outline",
    "outline-color",
    "box-sizing",
    "box-shadow",
    "font",
    "font-family",
    "font-size",
    "font-style",
    "font-weight",
    "line-height",
    "letter-spacing",
    "text-align",
    "text-decoration",
    "text-transform",
    "text-shadow",
    "text-overflow",
    "white-space",
    "vertical-align",
    "visibility",
    "opacity",
    "overflow",
    "overflow-x",
    "overflow-y",
    "cursor",
    "transform",
    "transform-origin",
    "transition",
    "animation",
    "flex",
    "flex-direction",
    "flex-wrap",
    "flex-grow",
    "flex-shrink",
    "flex-basis",
    "justify-content",
    "align-items",
    "align-self",
    "order",
    "gap",
    "grid-template-columns",
    "grid-template-rows",
    "pointer-events",
    "content",
    "filter",
    "fill",
    "stroke",
    "caret-color",
    "accent-color",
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
    let prop = prop_name(prop.trim().to_string());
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

/// A property name argument: ASCII-lowercased unless it is a custom property.
fn prop_name(s: String) -> String {
    if s.starts_with("--") {
        s
    } else {
        s.to_ascii_lowercase()
    }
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
                let v = get_prop(&h.shared.borrow(), &h, kebab);
                Ok(JsString::from(v).into())
            })
            .to_js_function(&realm);
            let setter = NativeFunction::from_copy_closure(move |this, args, ctx| {
                let h = decl_handle(this)?;
                let v = arg_css(args, 0, ctx)?;
                if set_prop(&mut h.shared.borrow_mut(), &h, kebab, &v, false) {
                    super::observer::record_attribute(ctx, h.id, "style");
                }
                Ok(JsValue::undefined())
            })
            .to_js_function(&realm);
            let camel = if kebab == "float" {
                "cssFloat".to_string()
            } else {
                camel_case(kebab)
            };
            for name in [kebab.to_string(), camel] {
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
    let name = prop_name(arg_str(args, 0, ctx)?);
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
    let name = prop_name(arg_str(args, 0, ctx)?);
    let v = get_prop(&h.shared.borrow(), &h, &name);
    Ok(JsString::from(v).into())
}

/// `removeProperty(name)`: returns the old value; no mutation record when
/// the property was not set.
fn remove_property(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let h = decl_handle(this)?;
    let name = prop_name(arg_str(args, 0, ctx)?);
    let old = get_prop(&h.shared.borrow(), &h, &name);
    if set_prop(&mut h.shared.borrow_mut(), &h, &name, "", false) {
        super::observer::record_attribute(ctx, h.id, "style");
    }
    Ok(JsString::from(old).into())
}

fn get_property_priority(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let h = decl_handle(this)?;
    let name = prop_name(arg_str(args, 0, ctx)?);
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

// --- classList ---

fn class_set(doc: &Document, h: &NodeHandle) -> Vec<String> {
    doc.get_attribute(h.id, "class")
        .unwrap_or("")
        .split_ascii_whitespace()
        .map(|s| s.to_string())
        .collect()
}

fn write_class_set(doc: &mut Document, h: &NodeHandle, set: &[String]) {
    if set.is_empty() {
        doc.remove_attribute(h.id, "class");
    } else {
        doc.set_attribute(h.id, "class", &set.join(" "));
    }
}

/// Build the `el.classList` object: `add`/`remove`/`contains`/`toggle` over the
/// `class` attribute as a space-split set.
pub(crate) fn class_list_object(h: NodeHandle, ctx: &mut Context) -> JsResult<JsValue> {
    let mut init = ObjectInitializer::new(ctx);

    init.function(
        {
            let h = h.clone();
            NativeFunction::from_copy_closure_with_captures(
                move |_t, args, cap: &NodeHandle, ctx| {
                    let c = arg_str(args, 0, ctx)?;
                    {
                        let mut doc = cap.shared.borrow_mut();
                        let mut set = class_set(&doc, cap);
                        if !c.is_empty() && !set.contains(&c) {
                            set.push(c);
                            write_class_set(&mut doc, cap, &set);
                        }
                    }
                    super::observer::record_attribute(ctx, cap.id, "class");
                    Ok(JsValue::undefined())
                },
                h,
            )
        },
        js_string!("add"),
        1,
    );
    init.function(
        {
            let h = h.clone();
            NativeFunction::from_copy_closure_with_captures(
                move |_t, args, cap: &NodeHandle, ctx| {
                    let c = arg_str(args, 0, ctx)?;
                    {
                        let mut doc = cap.shared.borrow_mut();
                        let mut set = class_set(&doc, cap);
                        set.retain(|x| *x != c);
                        write_class_set(&mut doc, cap, &set);
                    }
                    super::observer::record_attribute(ctx, cap.id, "class");
                    Ok(JsValue::undefined())
                },
                h,
            )
        },
        js_string!("remove"),
        1,
    );
    init.function(
        {
            let h = h.clone();
            NativeFunction::from_copy_closure_with_captures(
                move |_t, args, cap: &NodeHandle, ctx| {
                    let c = arg_str(args, 0, ctx)?;
                    let doc = cap.shared.borrow();
                    Ok(JsValue::from(class_set(&doc, cap).contains(&c)))
                },
                h,
            )
        },
        js_string!("contains"),
        1,
    );
    init.function(
        {
            let h = h.clone();
            NativeFunction::from_copy_closure_with_captures(
                move |_t, args, cap: &NodeHandle, ctx| {
                    let c = arg_str(args, 0, ctx)?;
                    // optional force argument
                    let force = args.get(1).map(|v| v.to_boolean());
                    let add = {
                        let mut doc = cap.shared.borrow_mut();
                        let mut set = class_set(&doc, cap);
                        let present = set.contains(&c);
                        let add = force.unwrap_or(!present);
                        if add && !present {
                            set.push(c);
                        } else if !add && present {
                            set.retain(|x| *x != c);
                        }
                        write_class_set(&mut doc, cap, &set);
                        add
                    };
                    super::observer::record_attribute(ctx, cap.id, "class");
                    Ok(JsValue::from(add))
                },
                h,
            )
        },
        js_string!("toggle"),
        1,
    );
    init.function(
        {
            let h = h.clone();
            NativeFunction::from_copy_closure_with_captures(
                move |_t, args, cap: &NodeHandle, ctx| {
                    let old = arg_str(args, 0, ctx)?;
                    let new = arg_str(args, 1, ctx)?;
                    {
                        let mut doc = cap.shared.borrow_mut();
                        let mut set = class_set(&doc, cap);
                        if !set.contains(&old) {
                            return Ok(JsValue::from(false));
                        }
                        // Replace old's token in place (first position), drop any
                        // other occurrence of new to keep the set unique.
                        let mut out: Vec<String> = Vec::with_capacity(set.len());
                        for tok in set.drain(..) {
                            if tok == old {
                                out.push(new.clone());
                            } else if tok != new {
                                out.push(tok);
                            }
                        }
                        write_class_set(&mut doc, cap, &out);
                    }
                    super::observer::record_attribute(ctx, cap.id, "class");
                    Ok(JsValue::from(true))
                },
                h,
            )
        },
        js_string!("replace"),
        2,
    );
    init.function(
        {
            let h = h.clone();
            NativeFunction::from_copy_closure_with_captures(
                move |_t, args, cap: &NodeHandle, ctx| {
                    let idx = args.first().map(|v| v.to_number(ctx)).transpose()?;
                    let doc = cap.shared.borrow();
                    let set = class_set(&doc, cap);
                    let i = idx.unwrap_or(0.0);
                    if i < 0.0 || i.fract() != 0.0 {
                        return Ok(JsValue::null());
                    }
                    match set.get(i as usize) {
                        Some(s) => Ok(JsString::from(s.as_str()).into()),
                        None => Ok(JsValue::null()),
                    }
                },
                h,
            )
        },
        js_string!("item"),
        1,
    );

    // `length` accessor: token count. accessor_prop is String-only, so build
    // the numeric getter inline (mirrors accessor_prop's structure).
    let realm = init.context().realm().clone();
    let getter = {
        let h = h.clone();
        NativeFunction::from_copy_closure_with_captures(
            move |_t, _a, cap: &NodeHandle, _ctx| {
                let doc = cap.shared.borrow();
                Ok(JsValue::from(class_set(&doc, cap).len() as u32))
            },
            h,
        )
    };
    let getter = FunctionObjectBuilder::new(&realm, getter).build();
    init.accessor(js_string!("length"), Some(getter), None, Attribute::all());

    Ok(init.build().into())
}
