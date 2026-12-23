//! E107-M6: the `CSS` namespace and the `CSSStyleDeclaration` class. (E108-M3:
//! the sheets and rules are in `sheets.js`.)

use boa_engine::object::ObjectInitializer;
use boa_engine::property::Attribute;
use boa_engine::{js_string, Context, JsResult, JsString, JsValue, NativeFunction};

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

#[cfg(test)]
mod e107_tests {
    use std::rc::Rc;

    use starfish_net::{LocalLoader, Url};

    /// Run `html`'s scripts with `css` as the author sheet; the first console line.
    fn run(html: &str, css: &str) -> String {
        // E108-M3: the sheets scripts see are the document's.
        let mut doc = starfish_html::parse(&format!("<style>{css}</style>{html}"));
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

    /// E152-M4: ranges are for the descriptors of an `@font-face` only, and stay in the
    /// sheet when a script changes something else in it.
    #[test]
    fn font_face_rules_keep_their_ranges() {
        let r = run(
            "<div id=d></div><script>
             const sheet = document.styleSheets[0], { style } = sheet.cssRules[0], o = [];
             o.push(style.fontWeight); style.fontStretch = '75% 125%'; style.fontStyle = 'red';
             sheet.insertRule('p { color: red }', 1); o.push(sheet.cssRules[0].cssText);
             const s = document.getElementById('d').style; s.fontWeight = '100 900';
             o.push(s.fontWeight + document.querySelector('style').sheet.cssRules.length);
             console.log(o.join('|'))</script>",
            "@font-face { font-family: V; src: url(v.woff2); font-weight: 100 900 }",
        );
        let text = "@font-face { font-family: V; src: url(v.woff2); font-weight: 100 900; \
                    font-stretch: 75% 125%; }";
        assert_eq!(r, format!("100 900|{text}|2"));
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
