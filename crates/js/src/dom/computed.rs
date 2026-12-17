//! E8-M1 `getComputedStyle(el)`: an on-demand cascade over the current DOM +
//! the author sheets collected before scripts, returning a read-only object of
//! resolved-value strings for a pragmatic property subset, plus
//! `getPropertyValue(name)`. These are COMPUTED values (cascade + inheritance),
//! NOT post-layout geometry (`offsetWidth`/`getBoundingClientRect` are deferred).

use boa_engine::object::ObjectInitializer;
use boa_engine::property::Attribute;
use boa_engine::{js_string, Context, JsNativeError, JsResult, JsString, JsValue, NativeFunction};
use starfish_style::{
    ComputedStyle, ContentSize, Display, Float, Length, Overflow, PointerEvents, Position, Rgba, TextAlign,
    Visibility, CURSOR_KEYWORDS,
};

use super::{DomState, NodeHandle};

// Test-only: counts the (re)stylings; a cache hit does not bump it (E11-M3).
#[cfg(test)]
thread_local! {
    pub(crate) static STYLE_TREE_REBUILDS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// `window.getComputedStyle(el)` — runs `style_tree` over the current DOM and the
/// pre-script author sheets, then returns the queried element's resolved style as
/// a read-only object. A detached / non-element argument yields the initial style.
pub(crate) fn get_computed_style(
    _t: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> JsResult<JsValue> {
    let el = args
        .first()
        .and_then(|v| v.as_object())
        .and_then(|o| o.downcast_ref::<NodeHandle>().map(|h| h.clone()))
        .ok_or_else(|| {
            JsNativeError::typ().with_message("getComputedStyle: argument is not an element")
        })?;

    let host = ctx.realm().host_defined();
    let state = host
        .get::<DomState>()
        .ok_or_else(|| JsNativeError::typ().with_message("DOM not initialized"))?;
    let (computed, keep_auto) = {
        let tree = state.styled();
        let mut computed = tree
            .get(el.id)
            .cloned()
            .unwrap_or_else(ComputedStyle::initial);
        // E107-M6: `min-width/height: auto` resolves to `auto` only on a
        // generated flex / grid item or a box with an `aspect-ratio`, else 0px.
        let doc = state.doc.borrow();
        let parent = doc.parent(el.id).and_then(|p| tree.get(p));
        let item = parent.is_some_and(|p| {
            matches!(
                p.display,
                Display::Flex | Display::InlineFlex | Display::Grid | Display::InlineGrid
            )
        });
        // E108-M3: a float, an absolutely positioned box and a flex / grid item
        // are blockified (CSS Display §2.7).
        if item
            || computed.float != Float::None
            || matches!(computed.position, Position::Absolute | Position::Fixed)
        {
            computed.display = match computed.display {
                Display::Inline
                | Display::InlineBlock
                | Display::TableRowGroup
                | Display::TableHeaderGroup
                | Display::TableFooterGroup
                | Display::TableCaption
                | Display::TableColumn
                | Display::TableColumnGroup
                | Display::TableRow
                | Display::TableCell => Display::Block,
                Display::InlineFlex => Display::Flex,
                Display::InlineGrid => Display::Grid,
                Display::InlineTable => Display::Table,
                d => d,
            };
        }
        let mut anc = Some(el.id);
        let mut rendered = true;
        while let Some(a) = anc {
            rendered &= tree.get(a).is_none_or(|s| s.display != Display::None);
            anc = doc.parent(a);
        }
        let keep_auto = rendered && (item || computed.aspect_ratio.is_some());
        (computed, keep_auto)
    };
    drop(host); // release the host_defined borrow before taking &mut ctx
    build_computed_style_object(&computed, keep_auto, ctx)
}

/// Resolved value for a kebab-case CSS property name, or `""` for an unlisted one.
fn property_value(c: &ComputedStyle, keep_auto: bool, name: &str) -> String {
    // E107-M6: resolved `min-width` / `min-height`.
    let min_size = |l: &Length| match l {
        Length::Auto if keep_auto => "auto".to_string(),
        Length::Auto => "0px".to_string(),
        l => fmt_length(l),
    };
    match name {
        "color" => fmt_rgba(c.color),
        "background-color" => fmt_rgba(c.background_color),
        "display" if c.list_item && c.display == Display::Block => "list-item".to_string(),
        "display" => fmt_display(c.display).to_string(),
        "font-size" => format!("{}px", fmt_num(c.font_size)),
        "font-weight" => c.font_weight.0.to_string(),
        "width" => fmt_length(&c.width),
        "height" => fmt_length(&c.height),
        "margin-top" => fmt_length(&c.margin_top),
        "margin-right" => fmt_length(&c.margin_right),
        "margin-bottom" => fmt_length(&c.margin_bottom),
        "margin-left" => fmt_length(&c.margin_left),
        "padding-top" => fmt_length(&c.padding_top),
        "padding-right" => fmt_length(&c.padding_right),
        "padding-bottom" => fmt_length(&c.padding_bottom),
        "padding-left" => fmt_length(&c.padding_left),
        "text-align" => fmt_text_align(c.text_align).to_string(),
        "opacity" => fmt_num(c.opacity),
        "min-width" => min_size(&c.min_width),   // E107-M6
        "min-height" => min_size(&c.min_height), // E107-M6
        "z-index" => c.z_index.map_or("auto".into(), |z| z.to_string()), // E107-M6
        // E105-M3c: what automation tools ask.
        "visibility" => match c.visibility {
            Visibility::Visible => "visible",
            Visibility::Hidden => "hidden",
            Visibility::Collapse => "collapse",
        }
        .into(),
        "cursor" => CURSOR_KEYWORDS[c.cursor as usize].into(),
        "pointer-events" => match c.pointer_events {
            PointerEvents::Auto => "auto",
            PointerEvents::None => "none",
        }
        .into(),
        "position" => match c.position {
            Position::Static => "static",
            Position::Relative => "relative",
            Position::Absolute => "absolute",
            Position::Fixed => "fixed",
            Position::Sticky => "sticky",
        }
        .into(),
        // The engine keeps one value for both axes.
        "overflow" if c.overflow.x != c.overflow.y => {
            format!("{} {}", fmt_overflow(c.overflow.x), fmt_overflow(c.overflow.y))
        }
        "overflow" | "overflow-x" => fmt_overflow(c.overflow.x).into(),
        "overflow-y" => fmt_overflow(c.overflow.y).into(),
        _ => String::new(),
    }
}

fn fmt_overflow(o: Overflow) -> &'static str {
    match o {
        Overflow::Visible => "visible",
        Overflow::Hidden => "hidden",
        Overflow::Clip => "clip",
        Overflow::Scroll => "scroll",
        Overflow::Auto => "auto",
    }
}

/// camelCase JS property → kebab-case CSS name, for the data-property snapshot.
const PROPS: &[(&str, &str)] = &[
    ("color", "color"),
    ("backgroundColor", "background-color"),
    ("display", "display"),
    ("fontSize", "font-size"),
    ("fontWeight", "font-weight"),
    ("width", "width"),
    ("height", "height"),
    ("marginTop", "margin-top"),
    ("marginRight", "margin-right"),
    ("marginBottom", "margin-bottom"),
    ("marginLeft", "margin-left"),
    ("paddingTop", "padding-top"),
    ("paddingRight", "padding-right"),
    ("paddingBottom", "padding-bottom"),
    ("paddingLeft", "padding-left"),
    ("textAlign", "text-align"),
    ("opacity", "opacity"),
    ("minWidth", "min-width"),   // E107-M6
    ("minHeight", "min-height"), // E107-M6
    ("zIndex", "z-index"),       // E107-M6
    ("visibility", "visibility"), // E105-M3c
    ("cursor", "cursor"),
    ("pointerEvents", "pointer-events"),
    ("position", "position"),
    ("overflow", "overflow"),
    ("overflowX", "overflow-x"),
    ("overflowY", "overflow-y"),
];

/// Build the read-only `CSSStyleDeclaration`-like snapshot object: a read-only
/// data property per listed camelCase name (enumerable) and per kebab name
/// (non-enumerable, for `getPropertyValue` to read off `this`), plus a
/// `getPropertyValue(name)` method.
fn build_computed_style_object(
    c: &ComputedStyle,
    keep_auto: bool,
    ctx: &mut Context,
) -> JsResult<JsValue> {
    let mut init = ObjectInitializer::new(ctx);
    for &(camel, kebab) in PROPS {
        let v = property_value(c, keep_auto, kebab);
        // Read-only data property: ENUMERABLE only (writable + configurable off).
        init.property(
            js_string!(camel),
            JsString::from(v.clone()),
            Attribute::ENUMERABLE,
        );
        if camel != kebab {
            // Hidden mirror under the kebab name so getPropertyValue resolves it
            // off `this` (no non-Trace Rust capture needed).
            init.property(js_string!(kebab), JsString::from(v), Attribute::empty());
        }
    }
    init.function(
        NativeFunction::from_fn_ptr(get_property_value),
        js_string!("getPropertyValue"),
        1,
    );
    Ok(init.build().into())
}

/// `getPropertyValue(name)` — looks up the (kebab-cased) property mirrored on the
/// snapshot object; unlisted names return `""`.
fn get_property_value(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let name = match args.first() {
        Some(v) => v
            .to_string(ctx)?
            .to_std_string_escaped()
            .to_ascii_lowercase(),
        None => return Ok(JsString::from("").into()),
    };
    let Some(obj) = this.as_object() else {
        return Ok(JsString::from("").into());
    };
    let key = boa_engine::property::PropertyKey::from(JsString::from(name));
    match obj.get(key, ctx)? {
        v if v.is_string() => Ok(v),
        _ => Ok(JsString::from("").into()),
    }
}

/// E107-M6: CSSOM colour serialisation (alpha rounded to 2–3 decimals).
fn fmt_rgba(c: Rgba) -> String {
    starfish_css::serialize_rgba(c)
}

fn fmt_length(l: &Length) -> String {
    match l {
        Length::Px(n) => format!("{}px", fmt_num(*n)),
        Length::Percent(n) => format!("{}%", fmt_num(*n)),
        Length::Auto => "auto".to_string(),
        Length::Content(ContentSize::Min) => "min-content".to_string(), // E108-M4
        Length::Content(ContentSize::Max) => "max-content".to_string(),
        Length::Content(ContentSize::Fit) => "fit-content".to_string(),
        // calc() linear form (E13-M2): `calc(<percent>% + <px>px)`.
        Length::Calc { px, percent } => {
            format!("calc({}% + {}px)", fmt_num(*percent), fmt_num(*px))
        }
        // Math-function tree (E24-M1), e.g. `min(300px, 50%)`.
        Length::Math(m) => m.to_css_string(),
    }
}

/// Format a number without a trailing `.0` ("16" not "16.0"; "0.5" stays).
fn fmt_num(n: f32) -> String {
    if n.fract() == 0.0 {
        format!("{}", n as i64)
    } else {
        format!("{n}")
    }
}

fn fmt_display(d: Display) -> &'static str {
    match d {
        Display::Block => "block",
        Display::Inline => "inline",
        Display::InlineBlock => "inline-block",
        Display::Flex => "flex",
        Display::InlineFlex => "inline-flex",
        Display::Grid => "grid",
        Display::InlineGrid => "inline-grid",
        Display::Table => "table",
        Display::InlineTable => "inline-table",
        Display::TableRowGroup => "table-row-group",
        Display::TableHeaderGroup => "table-header-group",
        Display::TableFooterGroup => "table-footer-group",
        Display::TableCaption => "table-caption",
        Display::TableColumn => "table-column",
        Display::TableColumnGroup => "table-column-group",
        Display::TableRow => "table-row",
        Display::TableCell => "table-cell",
        Display::Contents => "contents", // E34-M1
        Display::FlowRoot => "flow-root", // E34-M2
        Display::None => "none",
    }
}

fn fmt_text_align(a: TextAlign) -> &'static str {
    match a {
        TextAlign::Start => "start",
        TextAlign::End => "end",
        TextAlign::Left => "left",
        TextAlign::Right => "right",
        TextAlign::Center => "center",
        TextAlign::Justify => "justify",
    }
}
