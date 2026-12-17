//! E52-M1 read-only CSSOM: `document.styleSheets` → `CSSStyleSheet` objects,
//! each with `cssRules` (alias `rules`) → `CSSStyleRule`s exposing
//! `selectorText`, `cssText`, and `style.cssText`.
//!
//! Everything is built eagerly as plain `JsObject`s from the `author_sheets`
//! snapshot in [`DomState`] (mirroring `customElements`/`storage`). The sheets
//! are frozen during script execution and these objects are read-only, so a
//! fresh-each-call construction needs no live binding.
//!
//! Selectors keep no verbatim source text in the model, so `selectorText` is a
//! best-effort reconstruction: faithful for the common tag/class/id/attribute
//! forms (`p`, `.x`, `#main`, `div.item`, `a[href]`, `div > p`); structural and
//! functional pseudo-classes are emitted as a `:name` placeholder. Declarations
//! serialize as `name: value` from the verbatim `Value::raw`.
//!
//! Non-goals (deferred to later E52 work / roadmap): write side
//! (`insertRule`/`deleteRule`), `@media`/`@keyframes`/at-rule objects, and
//! `CSSRule` type constants.

use boa_engine::object::ObjectInitializer;
use boa_engine::property::{Attribute, PropertyDescriptor};
use boa_engine::{js_string, Context, JsObject, JsResult, JsString, JsValue, NativeFunction};
use starfish_css::model::{Declaration, Rule, Stylesheet};
use starfish_css::selector::{Combinator, Compound, Selector, SelectorPart};

/// Best-effort serialization of one complex selector (a single comma-list entry).
fn serialize_selector(sel: &Selector) -> String {
    let mut out = String::new();
    for part in &sel.parts {
        match part {
            SelectorPart::Compound(c) => out.push_str(&serialize_compound(c)),
            SelectorPart::Combinator(comb) => out.push_str(match comb {
                Combinator::Descendant => " ",
                Combinator::Child => " > ",
                Combinator::NextSibling => " + ",
                Combinator::SubsequentSibling => " ~ ",
            }),
        }
    }
    out
}

/// Serialize a compound selector (`div.item#main[href]`), common forms only.
fn serialize_compound(c: &Compound) -> String {
    let mut out = String::new();
    if let Some(tag) = &c.tag {
        out.push_str(tag);
    } else if c.universal {
        out.push('*');
    }
    for id in &c.ids {
        out.push('#');
        out.push_str(id);
    }
    for class in &c.classes {
        out.push('.');
        out.push_str(class);
    }
    for attr in &c.attrs {
        out.push('[');
        out.push_str(&attr.name);
        out.push(']');
    }
    out
}

/// Serialize a declaration block: `"color: red; font-size: 12px;"`.
fn serialize_declarations(decls: &[Declaration]) -> String {
    let mut out = String::new();
    for d in decls {
        out.push_str(&d.name);
        out.push_str(": ");
        out.push_str(&d.value.raw);
        if d.important {
            out.push_str(" !important");
        }
        out.push(';');
        out.push(' ');
    }
    let trimmed = out.trim_end();
    trimmed.to_string()
}

/// Build the `CSSStyleRule.style` object (read-only `cssText`).
fn build_style(decls: &[Declaration], ctx: &mut Context) -> JsObject {
    let css = serialize_declarations(decls);
    let mut init = ObjectInitializer::new(ctx);
    init.property(
        js_string!("cssText"),
        js_string!(css),
        Attribute::READONLY | Attribute::ENUMERABLE,
    );
    init.build()
}

/// Build one `CSSStyleRule`: `selectorText`, `cssText`, `style`.
fn build_rule(rule: &Rule, ctx: &mut Context) -> JsObject {
    let selector_text = rule
        .selectors
        .iter()
        .map(serialize_selector)
        .collect::<Vec<_>>()
        .join(", ");
    let decls = serialize_declarations(&rule.declarations);
    let css_text = format!("{selector_text} {{ {decls} }}");
    let style = build_style(&rule.declarations, ctx);

    let mut init = ObjectInitializer::new(ctx);
    init.property(
        js_string!("selectorText"),
        js_string!(selector_text),
        Attribute::READONLY | Attribute::ENUMERABLE,
    );
    init.property(
        js_string!("cssText"),
        js_string!(css_text),
        Attribute::READONLY | Attribute::ENUMERABLE,
    );
    init.property(
        js_string!("style"),
        JsValue::from(style),
        Attribute::READONLY | Attribute::ENUMERABLE,
    );
    init.build()
}

/// Build one `CSSStyleSheet`: `cssRules` (alias `rules`) array of `CSSStyleRule`.
fn build_sheet(sheet: &Stylesheet, ctx: &mut Context) -> JsObject {
    let rules: Vec<JsValue> = sheet
        .rules
        .iter()
        .map(|r| JsValue::from(build_rule(r, ctx)))
        .collect();
    let arr = boa_engine::object::builtins::JsArray::from_iter(rules, ctx);
    add_item(&arr, ctx); // E107-M6
    let arr_val = JsValue::from(arr);

    let mut init = ObjectInitializer::new(ctx);
    init.property(
        js_string!("cssRules"),
        arr_val.clone(),
        Attribute::READONLY | Attribute::ENUMERABLE,
    );
    init.property(
        js_string!("rules"),
        arr_val,
        Attribute::READONLY | Attribute::ENUMERABLE,
    );
    init.build()
}

/// Build the `document.styleSheets` value: a `JsArray` of `CSSStyleSheet`
/// objects, one per author sheet. Constructed fresh from the snapshot.
pub(crate) fn build_style_sheets(sheets: &[Stylesheet], ctx: &mut Context) -> JsValue {
    let objs: Vec<JsValue> = sheets
        .iter()
        .map(|s| JsValue::from(build_sheet(s, ctx)))
        .collect();
    let arr = boa_engine::object::builtins::JsArray::from_iter(objs, ctx);
    add_item(&arr, ctx); // E107-M6
    JsValue::from(arr)
}

// --- E107-M6: `CSS` namespace, `CSSStyleDeclaration`, list `item()` ---

/// Install the `CSS` namespace (`supports`, `escape`) and register the
/// `CSSStyleDeclaration` class that `el.style` objects are built from.
pub(crate) fn install(ctx: &mut Context) -> JsResult<()> {
    ctx.register_global_class::<super::style::StyleDecl>()?;
    let css = ObjectInitializer::new(ctx)
        .function(
            NativeFunction::from_fn_ptr(css_supports),
            js_string!("supports"),
            1,
        )
        .function(
            NativeFunction::from_fn_ptr(css_escape),
            js_string!("escape"),
            1,
        )
        .build();
    ctx.register_global_property(
        js_string!("CSS"),
        css,
        Attribute::WRITABLE | Attribute::CONFIGURABLE,
    )
}

fn arg(args: &[JsValue], i: usize, ctx: &mut Context) -> JsResult<String> {
    match args.get(i) {
        Some(v) => Ok(v.to_string(ctx)?.to_std_string_escaped()),
        None => Ok(String::new()),
    }
}

/// `CSS.supports(prop, value)` / `CSS.supports("(prop: value)")`.
/// shortcut: the one-argument form takes a single parenthesised declaration
/// (no `and` / `or` / `not` / `selector()`), upgrade when a page needs more.
fn css_supports(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let ok = if args.len() >= 2 {
        super::style::supports(&arg(args, 0, ctx)?, &arg(args, 1, ctx)?)
    } else {
        let cond = arg(args, 0, ctx)?;
        let inner = cond
            .trim()
            .strip_prefix('(')
            .and_then(|c| c.strip_suffix(')'));
        match inner.and_then(|c| c.split_once(':')) {
            Some((p, v)) => super::style::supports(p, v),
            None => false,
        }
    };
    Ok(JsValue::from(ok))
}

/// `CSS.escape(ident)` — CSSOM "serialize an identifier".
fn css_escape(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let s = arg(args, 0, ctx)?;
    let cs: Vec<char> = s.chars().collect();
    let mut out = String::new();
    for (i, &c) in cs.iter().enumerate() {
        let leading_digit = i == 0 || (i == 1 && cs[0] == '-');
        match c {
            '\0' => out.push('\u{FFFD}'),
            '\u{1}'..='\u{1f}' | '\u{7f}' => out.push_str(&format!("\\{:x} ", c as u32)),
            '0'..='9' if leading_digit => out.push_str(&format!("\\{:x} ", c as u32)),
            '-' if cs.len() == 1 => out.push_str("\\-"),
            c if c >= '\u{80}' || c == '-' || c == '_' || c.is_ascii_alphanumeric() => out.push(c),
            c => {
                out.push('\\');
                out.push(c);
            }
        }
    }
    Ok(JsString::from(out).into())
}

/// `item(i)` on a `StyleSheetList` / `CSSRuleList` array: the entry or `null`.
fn list_item(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let Some(obj) = this.as_object() else {
        return Ok(JsValue::null());
    };
    let i = args
        .first()
        .map(|v| v.to_number(ctx))
        .transpose()?
        .unwrap_or(0.0);
    if i < 0.0 {
        return Ok(JsValue::null());
    }
    let v = obj.get(i as u32, ctx)?;
    Ok(if v.is_undefined() { JsValue::null() } else { v })
}

/// Give a list array a non-enumerable `item()` method.
fn add_item(arr: &JsObject, ctx: &mut Context) {
    let f = NativeFunction::from_fn_ptr(list_item).to_js_function(ctx.realm());
    let _ = arr.define_property_or_throw(
        js_string!("item"),
        PropertyDescriptor::builder()
            .value(f)
            .writable(true)
            .configurable(true)
            .enumerable(false),
        ctx,
    );
}

#[cfg(test)]
mod e107_tests {
    use std::rc::Rc;

    use starfish_net::{LocalLoader, Url};

    /// Run `html`'s scripts with `css` as the author sheet; the first console line.
    fn run(html: &str, css: &str) -> String {
        let mut doc = starfish_html::parse(html);
        let base = Url::parse("file:///x/index.html").unwrap();
        let sheets = Rc::new(vec![starfish_css::parse_stylesheet(css)]);
        let out = crate::run_scripts(&mut doc, &base, &LocalLoader, sheets, 800.0);
        assert!(out.errors.is_empty(), "{:?}", out.errors);
        out.console[0].text.clone()
    }

    #[test]
    fn style_declaration_validates_and_serialises_colours() {
        let r = run(
            "<div id=d></div><script>
             var s = document.getElementById('d').style, o = [];
             s.color = 'rgb(59 130 246 / .5)'; o.push(s.color);
             s.color = '#FEDCBA'; o.push(s.getPropertyValue('color'));
             s.color = 'rgb(10%, 50%, 0)'; o.push(s.color);
             s['background-color'] = 'lab(10% 20 30)'; o.push(s.backgroundColor);
             s.setProperty('color', 'red', 'important'); o.push(s.getPropertyPriority('color'));
             o.push(s.cssText); o.push(s.length + ':' + s.item(0) + ':' + s.item(5));
             s.setProperty('color', undefined); o.push(s.color);
             s.setProperty('color', null); o.push(s.color);
             s.opacity = 'auto'; o.push(s.opacity);
             o.push(s instanceof CSSStyleDeclaration);
             console.log(o.join('|'))</script>",
            "",
        );
        assert_eq!(
            r,
            "rgba(59, 130, 246, 0.5)|rgb(254, 220, 186)|rgb(254, 220, 186)|lab(10 20 30)|\
             important|color: red !important; background-color: lab(10 20 30);|2:color:|\
             red|||true"
        );
    }

    #[test]
    fn css_text_round_trip_and_attribute_kept() {
        let r = run(
            "<div id=d style='color:red'></div><script>
             var e = document.getElementById('d'), s = e.style, o = [];
             s.cssText = 'left: 10px; right: 20px'; o.push(s.cssText);
             s.cssText = 'color: black ! important'; o.push(s.cssText);
             s.color = ''; o.push(e.hasAttribute('style') + ':' + e.getAttribute('style'));
             e.style = 'top: 1px'; o.push(e.getAttribute('style'));
             console.log(o.join('|'))</script>",
            "",
        );
        assert_eq!(r, "left: 10px; right: 20px;|color: black !important;|true:|top: 1px;");
    }

    #[test]
    fn css_namespace_and_list_item() {
        let r = run(
            "<script>console.log([CSS.supports('color', 'rgb(1 2 3)'),
              CSS.supports('color', 'rgb(1, 2 3)'), CSS.supports('(color: red)'),
              CSS.escape('1a b'), document.styleSheets.item(0).cssRules.item(0).selectorText,
              document.styleSheets.item(1)].join('|'))</script>",
            "p { color: red }",
        );
        assert_eq!(r, "true|false|true|\\31 a\\ b|p|");
    }

    #[test]
    fn computed_colour_alpha_rounds_like_cssom() {
        let r = run(
            "<p id=p style='color: rgb(1 2 3 / 50%)'>x</p><script>
             console.log(getComputedStyle(document.getElementById('p')).color)</script>",
            "",
        );
        assert_eq!(r, "rgba(1, 2, 3, 0.5)");
    }

    #[test]
    fn computed_min_size_auto_and_z_index() {
        let r = run(
            "<div id=a></div><div style='display:flex'><div id=b></div></div>\
             <div style='display:none'><div style='display:grid'><div id=c></div></div></div>\
             <div id=d style='z-index: 5; position: relative'></div><script>
             var g = function (id) { return getComputedStyle(document.getElementById(id)); };
             console.log([g('a').minWidth, g('b').minHeight, g('c').minWidth, g('a').zIndex,
               g('d').zIndex].join('|'))</script>",
            "",
        );
        assert_eq!(r, "0px|auto|0px|auto|5");
    }
}
