//! E8-M1 `getComputedStyle(el)`. E108-M3: a live `CSSStyleDeclaration`
//! (`computed.js`) whose every property asks [`value`]: the cascade over the
//! current DOM, serialized by `starfish_style::serialize`, with the used sizes
//! of the box layout made.

use boa_engine::object::ObjectInitializer;
use boa_engine::property::Attribute;
use boa_engine::object::builtins::JsArray;
use boa_engine::{js_string, Context, JsResult, JsString, JsValue};
use starfish_style::serialize::{self, Used};
use starfish_style::{ComputedStyle, Display, Float, Length, Overflow, Position, PseudoElement};

use super::{DomState, NodeHandle};

// Test-only: counts the (re)stylings; a cache hit does not bump it (E11-M3).
#[cfg(test)]
thread_local! {
    pub(crate) static STYLE_TREE_REBUILDS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    /// E139-M10: the elements the animations were sampled on.
    pub(crate) static SAMPLED: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

const SHIM: &str = include_str!("computed.js");

/// Define `getComputedStyle` (after `cssom::install`: it needs `CSSStyleDeclaration`).
pub(crate) fn install(ctx: &mut Context) {
    let run = |ctx: &mut Context| -> JsResult<()> {
        let shim = ctx.eval_shared(SHIM)?;
        let shim = shim.as_callable().ok_or_else(|| super::type_err("computed shim is not a function"))?;
        let names: Vec<JsValue> = serialize::PROPERTIES.iter().map(|p| JsString::from(p.0).into()).collect();
        let names = JsArray::from_iter(names, ctx);
        let native = ObjectInitializer::new(ctx)
            .function(super::on_arg(value), js_string!("value"), 3)
            .function(super::on_arg(pseudo), js_string!("pseudo"), 1)
            .function(super::on_arg(element), js_string!("element"), 1)
            .function(super::on_arg(shown), js_string!("shown"), 1)
            .function(super::on_arg(custom), js_string!("custom"), 2)
            .property(js_string!("names"), names, Attribute::all())
            .build();
        shim.call(&JsValue::undefined(), &[native.into()], ctx).map(drop)
    };
    if let Err(e) = run(ctx) {
        debug_assert!(false, "computed shim failed: {e}");
    }
}

/// E231-M5: `:bef\\oRE` → `:before`, `::highlight( a` → `::highlight(a)`; another stays.
fn plain_pseudo(arg: &str) -> std::borrow::Cow<'_, str> {
    use starfish_css::tokenizer::{Token, Tokenizer};
    if !arg.contains(['\\', '(']) {
        return arg.into();
    }
    let mut from = Tokenizer::new(arg);
    let tokens: Vec<Token> = std::iter::from_fn(|| Some(from.next_token()).filter(|t| *t != Token::Eof)).collect();
    let inner = |rest: &[Token]| {
        let mut words = rest.iter().filter(|t| !matches!(t, Token::Whitespace | Token::RightParen));
        match (words.next(), words.next()) {
            (Some(Token::Ident(n)), None) => Some(starfish_css::escape_ident(n)),
            _ => None,
        }
    };
    match &tokens[..] {
        [Token::Colon, Token::Ident(n)] => format!(":{n}").into(),
        [Token::Colon, Token::Colon, Token::Ident(n)] => format!("::{n}").into(),
        [Token::Colon, Token::Colon, Token::Function(f), rest @ ..]
            if rest.iter().position(|t| *t == Token::RightParen).is_none_or(|i| i == rest.len() - 1) =>
        {
            inner(rest).map_or(arg.into(), |n| format!("::{f}({n})").into())
        }
        _ => arg.into(),
    }
}

/// The pseudo-element a `getComputedStyle` argument names: `Ok(None)` for the
/// element itself, `Err(())` for one that is not there.
fn pseudo_of(arg: &str) -> Result<Option<PseudoElement>, ()> {
    // E231-M5: what has no colon is ignored.
    if !arg.starts_with(':') {
        return Ok(None);
    }
    let arg = &*plain_pseudo(arg);
    if let Some(p) = super::view_transition::pseudo_of(arg) {
        return Ok(Some(PseudoElement::Transition(Box::new(p)))); // E234-M6
    }
    // E222-M2
    if arg.get(..12).is_some_and(|a| a.eq_ignore_ascii_case("::highlight(")) {
        let sheet = starfish_css::parse_stylesheet(&format!("{arg}{{}}"));
        let [rule] = &*sheet.rules else { return Err(()) };
        let [selector] = &*rule.selectors else { return Err(()) };
        return Ok(Some(selector.pseudo_element().filter(|_| selector.parts.len() == 1).cloned().ok_or(())?));
    }
    let name = arg.strip_prefix("::").or_else(|| {
        arg.strip_prefix(':')
            .filter(|n| ["before", "after", "first-letter", "first-line"].iter().any(|k| n.eq_ignore_ascii_case(k)))
    });
    Ok(Some(match name.map(str::to_ascii_lowercase).as_deref() {
        Some("before") => PseudoElement::Before,
        Some("after") => PseudoElement::After,
        Some("marker") => PseudoElement::Marker,
        Some("placeholder") => PseudoElement::Placeholder,
        Some("first-letter") => PseudoElement::FirstLetter,
        Some("first-line") => PseudoElement::FirstLine, // E115-M3
        Some("selection") => PseudoElement::Selection, // E222-M2
        _ => return Err(()),
    }))
}

/// `pseudo(arg)`: whether `arg` names the element or a pseudo-element of it.
fn pseudo(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let arg = args.first().filter(|a| !a.is_null_or_undefined()).map(|a| a.to_string(ctx)).transpose()?;
    Ok(pseudo_of(&arg.map(|a| a.to_std_string_escaped()).unwrap_or_default()).is_ok().into())
}

/// `element(value)`: whether `value` is an element, of whatever document.
fn element(_t: &JsValue, args: &[JsValue], _ctx: &mut Context) -> JsResult<JsValue> {
    let el = args.first().and_then(|a| NodeHandle::from_this(a).ok());
    Ok(el.is_some_and(|el| el.shared.borrow().tag_name(el.id).is_some()).into())
}

/// `shown(el)`: whether `el` has a style.
fn shown(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let el = NodeHandle::from_this(args.first().unwrap_or(&JsValue::undefined()))?;
    Ok(page_of(&el, ctx).is_some().into())
}

/// E228-M2: `custom(el, pseudo)`: the names of its custom properties.
fn custom(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let el = NodeHandle::from_this(args.first().unwrap_or(&JsValue::undefined()))?;
    let pseudo = args.get(1).map(|a| a.to_string(ctx)).transpose()?.unwrap_or_default();
    let pseudo = pseudo_of(&pseudo.to_std_string_escaped()).unwrap_or(None);
    let Some(realm) = page_of(&el, ctx) else { return Ok(JsArray::new(ctx)?.into()) };
    let (el, pseudo) = in_transition(el, pseudo);
    let old = ctx.enter_realm(realm);
    super::animation::flush(ctx);
    let style = style_of(&el, pseudo, ctx);
    ctx.enter_realm(old);
    let names: Vec<JsValue> = style.iter().flat_map(|s| serialize::custom_names(&s.0)).map(|n| JsString::from(n).into()).collect();
    Ok(JsArray::from_iter(names, ctx).into())
}

/// E234-M6: the node that a pseudo-element of a view transition is, if it is there.
fn in_transition(el: NodeHandle, pseudo: Option<PseudoElement>) -> (NodeHandle, Option<PseudoElement>) {
    let node = match &pseudo {
        Some(PseudoElement::Transition(p)) => super::view_transition::node_of(&el.shared.borrow(), el.id, p),
        _ => None,
    };
    match node {
        Some(id) => (NodeHandle { id, shared: el.shared.clone() }, None),
        None => (el, pseudo),
    }
}

/// E182: the realm whose page shows `el`: this one's, or a frame's. `None` when `el` is
/// outside the flat tree of its document, or that is no page's, or (E231-M5) the page of a
/// frame that is not rendered (Chrome).
fn page_of(el: &NodeHandle, ctx: &Context) -> Option<boa_engine::realm::Realm> {
    let realm = crate::frames::realm_with(ctx, &el.shared)?;
    let doc = el.shared.borrow();
    let inside = std::iter::successors(Some(el.id), |&n| doc.flat_parent(n)).any(|n| n == doc.root());
    (inside && !crate::frames::unrendered(&realm)).then_some(realm)
}

/// `value(el, pseudo, name)`: the value of property `name`, `undefined` for a
/// name that is not a property.
fn value(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let el = NodeHandle::from_this(args.first().unwrap_or(&JsValue::undefined()))?;
    let pseudo = args.get(1).filter(|a| !a.is_null_or_undefined()).map(|a| a.to_string(ctx)).transpose()?;
    let pseudo = pseudo_of(&pseudo.map(|a| a.to_std_string_escaped()).unwrap_or_default()).unwrap_or(None);
    let name = args.get(2).cloned().unwrap_or_default().to_string(ctx)?.to_std_string_escaped();
    let name = if name.starts_with("--") { name } else { name.to_ascii_lowercase() };
    let Some(realm) = page_of(&el, ctx) else {
        let known = serialize::value(&ComputedStyle::initial(), None, &name).is_some();
        return Ok(if known { js_string!().into() } else { JsValue::undefined() });
    };
    // (It is laid out as a fixed box: its containing block is the window.)
    let fixed = matches!(&pseudo, Some(PseudoElement::Transition(p)) if p.name.is_none()) && name == "position";
    let root = el.shared.borrow().document_element() == Some(el.id);
    let (el, pseudo) = in_transition(el, pseudo);
    if fixed && root {
        return Ok(js_string!("absolute").into());
    }
    let old = ctx.enter_realm(realm);
    let found = value_in_page(&el, pseudo, &name, ctx);
    ctx.enter_realm(old);
    found
}

fn value_in_page(el: &NodeHandle, pseudo: Option<PseudoElement>, name: &str, ctx: &mut Context) -> JsResult<JsValue> {
    super::animation::flush(ctx); // E139-M1
    crate::frames::fit(ctx); // (E231-M5: for its media queries)
    let Some((style, auto_min)) = style_of(el, pseudo.clone(), ctx) else {
        return Ok(JsValue::undefined());
    };
    // E227-M2: what an anchor makes of it.
    let asks = ["top", "right", "bottom", "left", "inset", "width", "height", "size", "margin", "-self"].iter().any(|k| name.contains(k));
    // (And where a box is that is absolutely positioned: CSSOM 1 §9.)
    let insets = match name {
        "top" => &[&style.top][..],
        "right" => &[&style.right],
        "bottom" => &[&style.bottom],
        "left" => &[&style.left],
        n if n.starts_with("inset") => &[&style.top, &style.right, &style.bottom, &style.left],
        _ => &[],
    };
    let absolute_box = matches!(style.position, Position::Absolute | Position::Fixed);
    let asks = asks && style.asks_anchor() || absolute_box && !insets.iter().all(|l| matches!(l, Length::Px(_)));
    let placed = if asks { super::geometry::placed_style(ctx, el.id, pseudo.clone())? } else { None };
    let style = match &style.position {
        Position::Relative | Position::Sticky if !insets.is_empty() && pseudo.is_none() => {
            moved(el, &style, ctx)?.unwrap_or(style)
        }
        _ => style,
    };
    let (style, inset) = placed.map_or((style.clone(), None), |(s, inset)| (s.unwrap_or(style.clone()), Some(inset)));
    // Only the sizes need a layout.
    let sized = ["width", "height", "size", "margin", "padding", "transform", "origin"].iter().any(|k| name.contains(k));
    // (A pseudo-element has no box then, where the content may have one.)
    let boxless = pseudo.is_some() && matches!(style.display, Display::Contents | Display::None);
    let used = match sized && !boxless {
        true => super::geometry::used_box(ctx, el.id, pseudo.clone())?.map(|u| Used { auto_min, ..u }),
        false => inset.map(|inset| Used { inset: Some(inset), ..Used::default() }),
    };
    // E201-M1: the tracks of a grid are those it has.
    let grid = matches!(style.display, starfish_style::Display::Grid | starfish_style::Display::InlineGrid);
    let tracks = match (name, pseudo.is_none() && grid) {
        ("grid-template-columns", true) => super::geometry::grid_tracks(ctx, el.id, 0)?,
        ("grid-template-rows", true) => super::geometry::grid_tracks(ctx, el.id, 1)?,
        _ => None,
    };
    let svg = || {
        let host = ctx.realm().host_defined();
        let state = host.get::<DomState>()?;
        super::svg::paint_property(state, el.id, name, style.color) // E117-M3
    };
    let Some(v) = tracks.or_else(svg).or_else(|| serialize::value(&style, used.as_ref(), name)) else {
        return Ok(JsValue::undefined());
    };
    // The engine keeps `appearance` as none, textfield (E116-M3) or not: a
    // form control's is then `auto`.
    let widget = || {
        let doc = el.shared.borrow();
        match doc.tag_name(el.id) {
            Some("input") => doc.get_attribute(el.id, "type").is_none_or(|t| !t.eq_ignore_ascii_case("hidden")),
            Some(t) => matches!(t, "select" | "button" | "textarea" | "meter" | "progress"),
            None => false,
        }
    };
    let keyword = style.appearance_none || style.appearance_textfield;
    let v = if name == "appearance" && !keyword && pseudo.is_none() && widget() {
        "auto".into()
    } else {
        v
    };
    let v = match v.contains("url(\"") {
        true => absolute(&v, &ctx.realm().host_defined().get::<DomState>().map(|s| s.document_base())),
        false => v,
    };
    Ok(JsString::from(v).into())
}

/// E231-M5: `style` with the insets a relative or sticky box has as lengths: a percentage of its
/// containing block or its scrollport, and for a relative one no `auto` (CSSOM 1 §9). `None`:
/// it has no box.
// shortcut: a math function of both stays; resolve it with the containing block when a page
// reads one back.
fn moved(el: &NodeHandle, style: &ComputedStyle, ctx: &mut Context) -> JsResult<Option<ComputedStyle>> {
    if super::geometry::used_box(ctx, el.id, None)?.is_none() {
        return Ok(None);
    }
    let sticky = style.position == Position::Sticky;
    let mut at = el.shared.borrow().flat_parent(el.id);
    let mut around = None;
    while let Some(n) = at.filter(|&n| el.shared.borrow().tag_name(n).is_some()) {
        let of = NodeHandle { shared: el.shared.clone(), id: n };
        let Some((s, _)) = style_of(&of, None, ctx) else { break };
        let scrolls = !matches!(s.overflow.x, Overflow::Visible | Overflow::Clip);
        if if sticky { scrolls } else { !matches!(s.display, Display::Contents | Display::Inline) } {
            around = super::geometry::used_box(ctx, n, None)?.map(|u| (u, s.height == Length::Auto));
            break;
        }
        at = el.shared.borrow().flat_parent(n);
    }
    let (width, height) = match around {
        Some((u, _)) if sticky => (u.width, Some(u.height)),
        Some((u, auto)) => (u.width, Some(u.height).filter(|_| !auto)),
        None => {
            let vp = ctx.realm().host_defined().get::<DomState>().map(|s| s.viewport.get());
            vp.map_or((0.0, None), |vp| (vp.width, Some(vp.height)))
        }
    };
    let px = |l: &Length, basis: Option<f32>| match *l {
        Length::Percent(p) => basis.map_or(Length::Auto, |b| Length::Px(b * p / 100.0)),
        Length::Calc { px, percent } => basis.map_or(Length::Auto, |b| Length::Px(px + b * percent / 100.0)),
        _ => l.clone(),
    };
    let mut style = style.clone();
    style.top = px(&style.top, height);
    style.bottom = px(&style.bottom, height);
    style.left = px(&style.left, Some(width));
    style.right = px(&style.right, Some(width));
    let pair = |a: &mut Length, b: &mut Length| match (&*a, &*b) {
        (Length::Auto, Length::Auto) => (*a, *b) = (Length::Px(0.0), Length::Px(0.0)),
        (Length::Auto, Length::Px(x)) => *a = Length::Px(-x),
        (Length::Px(x), Length::Auto) => *b = Length::Px(-x),
        _ => {}
    };
    if !sticky {
        pair(&mut style.top, &mut style.bottom);
        pair(&mut style.left, &mut style.right);
    }
    Ok(Some(style))
}

/// `url("x.png")` with the address the document has it at, as browsers write it.
fn absolute(v: &str, base: &Option<starfish_net::Url>) -> String {
    let mut out = String::new();
    let mut rest = v;
    while let Some(at) = rest.find("url(\"") {
        let (head, tail) = rest.split_at(at + 5);
        out += head;
        let end = tail.find("\")").unwrap_or(tail.len());
        let url = &tail[..end];
        out += &base.as_ref().and_then(|b| b.join(url).ok()).map_or_else(|| url.to_string(), |u| u.to_string());
        rest = &tail[end..];
    }
    out + rest
}

/// The style `getComputedStyle` reports for `el` (or its `pseudo`), and
/// whether `min-width: auto` stays `auto`.
pub(super) fn style_of(
    el: &NodeHandle,
    pseudo: Option<PseudoElement>,
    ctx: &Context,
) -> Option<(ComputedStyle, bool)> {
    let host = ctx.realm().host_defined();
    let state = host.get::<DomState>()?;
    let smil = super::svg::smil_styled(state); // E117-M3
    let styled = state.animated(); // E139-M1
    let tree = smil.as_deref().unwrap_or(&styled);
    let doc = state.doc.borrow();
    let own = tree.get(el.id);
    let own_style = pseudo.is_none();
    if let Some(pe @ (PseudoElement::Selection | PseudoElement::Highlight(_))) = &pseudo {
        let sheets = state.sheets();
        let vp = state.viewport.get();
        let of = starfish_style::with_highlights(&doc, &sheets, vp, tree, |of| of(el.id, pe));
        // Without a rule: its initial values.
        let none = || {
            let mut s = own.map_or_else(ComputedStyle::initial, ComputedStyle::inherit_from);
            s.text_decoration_propagated = starfish_style::DecorationBoxes::NONE;
            s
        };
        return Some((of.map_or_else(none, |h| h.style(own.map_or(ComputedStyle::initial().color, |o| o.color))), false));
    }
    let mut computed = pseudo
        .map_or(own.cloned(), |p| {
            let (marker, around) = (p == PseudoElement::Marker, matches!(p, PseudoElement::Before | PseudoElement::After));
            let made = tree.pseudo_style(el.id, p.clone()).cloned();
            let boxless = || state.shown.borrow().as_ref()?.boxless(state, el.id, p);
            let base = if marker { ComputedStyle::marker_base } else { ComputedStyle::inherit_from };
            let mut style = made.or_else(boxless).or_else(|| own.map(base))?;
            // E236-M4: an outside marker is a block.
            if marker && own.is_some_and(|o| o.list_item && o.list_style_position == starfish_style::ListStylePosition::Outside) {
                style.display = Display::Block;
            }
            if around && style.content == starfish_style::Content::Normal {
                style.content = starfish_style::Content::None;
            }
            Some(style)
        })
        .unwrap_or_else(ComputedStyle::initial);
    // E107-M6: `min-width/height: auto` resolves to `auto` only on a
    // generated flex / grid item or a box with an `aspect-ratio`, else 0px.
    // E141-M2: a `display: contents` box in between is not there.
    let first = if own_style { doc.parent(el.id) } else { Some(el.id) };
    let parent = std::iter::successors(first, |&p| doc.parent(p))
        .filter_map(|p| tree.get(p))
        .find(|p| p.display != Display::Contents);
    let item = parent.is_some_and(|p| {
        matches!(p.display, Display::Flex | Display::InlineFlex | Display::Grid | Display::InlineGrid)
    });
    // E108-M3: a float, an absolutely positioned box and a flex / grid item
    // are blockified (CSS Display §2.7).
    if item || computed.float != Float::None || matches!(computed.position, Position::Absolute | Position::Fixed) {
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
    let auto_min = rendered && (item || computed.aspect_ratio.is_some());
    Some((computed, auto_min))
}
