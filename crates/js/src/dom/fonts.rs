//! E152-M4: the CSS Font Loading API (`FontFace`, `document.fonts`), in `fonts.js`, over
//! the fonts of the document's measurer (`starfish_layout::WebFonts`).

use std::rc::Rc;

use boa_engine::object::builtins::JsArray;
use boa_engine::object::ObjectInitializer;
use boa_engine::{js_string, Context, JsArgs, JsResult, JsString, JsValue, NativeFunction, Source};
use starfish_layout::{FaceState, WebFonts};
use starfish_style::Viewport;

use super::DomState;

const SHIM: &str = include_str!("fonts.js");

/// What `fonts.js` calls the descriptors, in its order.
const DESCRIPTORS: [&str; 11] = [
    "font-style",
    "font-weight",
    "font-stretch",
    "unicode-range",
    "font-feature-settings",
    "font-variation-settings",
    "font-display",
    "ascent-override",
    "descent-override",
    "line-gap-override",
    "size-adjust",
];

/// Evaluate `fonts.js`. Runs after `window::install`.
pub(crate) fn install(ctx: &mut Context) {
    if let Err(e) = try_install(ctx) {
        debug_assert!(false, "fonts shim failed: {e}");
    }
}

fn try_install(ctx: &mut Context) -> JsResult<()> {
    let shim = ctx.eval(Source::from_bytes(SHIM))?;
    let shim = shim.as_callable().ok_or_else(|| super::type_err("fonts shim is not a function"))?;
    let native = |f| NativeFunction::from_fn_ptr(f);
    let native = ObjectInitializer::new(ctx)
        .function(native(rules), js_string!("rules"), 0)
        .function(native(values), js_string!("values"), 1)
        .function(native(state), js_string!("state"), 1)
        .function(native(add), js_string!("add"), 4)
        .function(native(set), js_string!("set"), 3)
        .function(native(show), js_string!("show"), 2)
        .function(native(needed), js_string!("needed"), 2)
        .function(native(load), js_string!("load"), 1)
        .function(native(flush), js_string!("flush"), 0)
        .build();
    shim.call(&JsValue::undefined(), &[native.into()], ctx).map(drop)
}

impl DomState {
    /// E152-M3: load the fonts text was measured without; whether there were any, and
    /// it has to be measured again.
    pub(crate) fn load_fonts(&self) -> bool {
        let fonts = self.measurer.borrow().clone();
        let loader = self.loader.get();
        let Some(web) = fonts.web_fonts().filter(|w| w.waits() && !loader.is_null()) else {
            return false;
        };
        // SAFETY: as `loader_and_base`: non-null only while the loader lives.
        let loader = unsafe { &*loader };
        let (client, csp) = {
            let doc = self.doc.borrow();
            let csp = starfish_net::csp::Csp::of(doc.csp());
            (crate::client_of(&doc, &self.current_url.borrow()), csp)
        };
        web.load(&|urls| starfish_net::fetch::fonts(loader, &client, &csp, urls));
        true
    }

    /// The fonts have the `@font-face` rules of `sheets` now.
    pub(crate) fn use_font_faces(&self, sheets: &Rc<Vec<starfish_css::Stylesheet>>) {
        let fonts = self.measurer.borrow().clone();
        let Some(web) = fonts.web_fonts() else { return };
        // (The measurer may be another one now.)
        let mut seen = self.font_rules.borrow_mut();
        if !seen.as_ref().is_some_and(|s| Rc::ptr_eq(&s.0, &fonts) && Rc::ptr_eq(&s.1, sheets)) {
            let base = self.document_base();
            let join = |url: &str| base.join(url).ok().map(String::from);
            web.set_rules(starfish_css::font_faces(sheets, join));
            *seen = Some((fonts.clone(), sheets.clone()));
        }
    }
}

/// `f` with the fonts of the document, which know its rules; `None`: there are none.
fn with<R>(ctx: &Context, f: impl FnOnce(&dyn WebFonts) -> R) -> Option<R> {
    let host = ctx.realm().host_defined();
    let state = host.get::<DomState>()?;
    state.use_font_faces(&state.sheets());
    let fonts = state.measurer.borrow().clone();
    fonts.web_fonts().map(f)
}

fn number(args: &[JsValue], ctx: &mut Context) -> JsResult<u32> {
    args.get_or_undefined(0).to_u32(ctx)
}

fn text(args: &[JsValue], i: usize, ctx: &mut Context) -> JsResult<String> {
    Ok(args.get_or_undefined(i).to_string(ctx)?.to_std_string_lossy())
}

fn numbers(all: Vec<u32>, ctx: &mut Context) -> JsValue {
    JsArray::from_iter(all.into_iter().map(JsValue::from), ctx).into()
}

/// `rules()`: the numbers of the faces of `@font-face` rules.
fn rules(_t: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let all = with(ctx, |web| {
        let css = web.faces().into_iter().filter(|f| f.css);
        css.map(|f| f.number).collect::<Vec<_>>()
    });
    Ok(numbers(all.unwrap_or_default(), ctx))
}

/// `values(face)`: its family and descriptors, `null` for one that has none of them.
fn values(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let n = number(args, ctx)?;
    let face = with(ctx, |web| web.faces().into_iter().find(|f| f.number == n)).flatten();
    let Some(face) = face else { return Ok(JsValue::null()) };
    let of = |name: &str| {
        let raw = face.rule.raw.iter().rev().find(|(n, _)| n == name);
        raw.and_then(|(_, v)| starfish_css::font_descriptor(name, v))
    };
    let all = DESCRIPTORS.iter().map(|name| of(name)).collect::<Vec<_>>();
    let all = std::iter::once(Some(face.rule.family.clone())).chain(all);
    let all: Vec<JsValue> =
        all.map(|v| v.map_or(JsValue::null(), |v| JsString::from(v).into())).collect();
    Ok(JsArray::from_iter(all, ctx).into())
}

/// `state(face)`.
fn state(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let n = number(args, ctx)?;
    let host = ctx.realm().host_defined();
    let fonts = host.get::<DomState>().map(|s| s.measurer.borrow().clone());
    let faces = fonts.as_ref().and_then(|f| f.web_fonts()).map(|web| web.faces());
    let face = faces.unwrap_or_default().into_iter().find(|f| f.number == n);
    Ok(match face.map(|f| f.state) {
        Some(FaceState::Unloaded) => js_string!("unloaded"),
        Some(FaceState::Error) => js_string!("error"),
        _ => js_string!("loaded"),
    }
    .into())
}

/// The descriptors in an array as `values` gives it, without the family.
fn descriptors(list: &JsValue, ctx: &mut Context) -> JsResult<Vec<(String, String)>> {
    let mut out = Vec::new();
    if let Some(list) = list.as_object() {
        for (i, name) in DESCRIPTORS.iter().enumerate() {
            let v = list.get(i as u32, ctx)?;
            if !v.is_null_or_undefined() {
                out.push((name.to_string(), v.to_string(ctx)?.to_std_string_lossy()));
            }
        }
    }
    Ok(out)
}

/// `add(family, source, descriptors)`: the number of a new face of the `src` or the
/// bytes `source`; `null` when something in it is not valid.
fn add(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let family = text(args, 0, ctx)?;
    let bytes = super::blob::bytes_of(args.get_or_undefined(1), ctx)?;
    let src = if bytes.is_none() { text(args, 1, ctx)? } else { "local(-)".into() };
    let more = descriptors(args.get_or_undefined(2), ctx)?;
    let base = ctx.realm().host_defined().get::<DomState>().map(|s| s.document_base());
    let Some(mut rule) = starfish_css::font_face(&family, &src, &more) else {
        return Ok(JsValue::null());
    };
    if bytes.is_some() {
        rule.src.clear();
    }
    for src in &mut rule.src {
        if let starfish_css::FontSrc::Url { url, .. } = src {
            let to = base.as_ref().and_then(|b| b.join(url).ok());
            *url = to.map(String::from).unwrap_or_default();
        }
    }
    let face = with(ctx, |web| web.add(rule, bytes));
    Ok(face.unwrap_or(0).into())
}

/// `set(face, values)`: whether they were valid, and are its own now.
fn set(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let n = number(args, ctx)?;
    let family = text(args, 1, ctx)?;
    let more = descriptors(args.get_or_undefined(2), ctx)?;
    let Some(rule) = starfish_css::font_face(&family, "local(-)", &more) else {
        return Ok(false.into());
    };
    with(ctx, |web| {
        web.change(n, &mut |f| {
            let src = std::mem::take(&mut f.rule.src);
            f.rule = starfish_css::FontFaceRule { src, ..rule.clone() };
        })
    });
    changed(ctx);
    Ok(true.into())
}

/// `show(face, on)`: text may use it, or not any more.
fn show(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let n = number(args, ctx)?;
    let on = args.get_or_undefined(1).to_boolean();
    with(ctx, |web| web.change(n, &mut |f| f.shown = on));
    changed(ctx);
    Ok(JsValue::undefined())
}

/// The text of the document may look another way.
fn changed(ctx: &Context) {
    if let Some(state) = ctx.realm().host_defined().get::<DomState>() {
        state.fonts_changed();
    }
}

/// `needed(font, text)`: the faces text in this `font` uses; `null`: that is no font.
fn needed(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let (font, text) = (text(args, 0, ctx)?, text(args, 1, ctx)?);
    let word = font.trim().to_ascii_lowercase();
    let wide = ["initial", "inherit", "unset", "default", "revert", "revert-layer"];
    let last = word.rsplit([' ', ',']).next().unwrap_or_default();
    if wide.contains(&last) || starfish_style::declaration_valid("font", &font) != Some(true) {
        return Ok(JsValue::null());
    }
    let doc = starfish_html::parse("<p>");
    let sheet = starfish_css::parse_stylesheet(&format!("p{{font:{font}}}"));
    let styled = starfish_style::style_tree_vp(&doc, &[sheet], Viewport::from_width(800.0));
    let p = (0..doc.node_count()).map(|i| starfish_dom::NodeId::from_index(i as u32));
    let p = p.filter(|&n| doc.tag_name(n) == Some("p")).find_map(|n| styled.get(n));
    let Some(s) = p else { return Ok(JsValue::null()) };
    let q = starfish_layout::font_of(s);
    let all = with(ctx, |web| web.needed(&text, &q)).unwrap_or_default();
    Ok(numbers(all, ctx))
}

/// `load(faces)`, together.
fn load(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let list = args.get_or_undefined(0).try_js_into::<Vec<u32>>(ctx)?;
    with(ctx, |web| list.iter().for_each(|&n| web.ask(n)));
    if let Some(state) = ctx.realm().host_defined().get::<DomState>() {
        if state.load_fonts() {
            state.fonts_changed();
        }
    }
    Ok(JsValue::undefined())
}

/// `flush()`: lay the document out, which loads the fonts its text needs.
fn flush(_t: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    super::animation::flush(ctx);
    if let Some(state) = ctx.realm().host_defined().get::<DomState>() {
        state.laid_out();
    }
    Ok(JsValue::undefined())
}
