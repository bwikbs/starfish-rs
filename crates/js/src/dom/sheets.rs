//! E108-M3: the live CSSOM. `sheets.js` keeps each sheet's rules; what they
//! become is written back here as text, which the document's styling reads
//! (`starfish_dom::Cssom`) in place of the sheet's source.

use boa_engine::object::builtins::JsArray;
use boa_engine::object::ObjectInitializer;
use boa_engine::{js_string, Context, JsResult, JsString, JsValue, NativeFunction};
use starfish_dom::{Document, NodeId, NodeKind, SheetText};

use super::{sheet_scan as scan, NodeHandle};

const SHIM: &str = include_str!("sheets.js");

pub(crate) fn install(ctx: &mut Context) {
    let run = |ctx: &mut Context| -> JsResult<()> {
        let shim = ctx.eval_shared(SHIM)?;
        let shim = shim.as_callable().ok_or_else(|| super::type_err("sheets shim is not a function"))?;
        let native = ObjectInitializer::new(ctx)
            .function(NativeFunction::from_fn_ptr(list), js_string!("list"), 1)
            .function(NativeFunction::from_fn_ptr(source), js_string!("source"), 1)
            .function(NativeFunction::from_fn_ptr(text), js_string!("text"), 1)
            .function(NativeFunction::from_fn_ptr(version), js_string!("version"), 1)
            .function(NativeFunction::from_fn_ptr(scan), js_string!("scan"), 1)
            .function(NativeFunction::from_fn_ptr(strip_text), js_string!("strip"), 1)
            .function(NativeFunction::from_fn_ptr(selector), js_string!("selector"), 1)
            .function(NativeFunction::from_fn_ptr(splice), js_string!("splice"), 4)
            .function(NativeFunction::from_fn_ptr(commit), js_string!("commit"), 2)
            .function(NativeFunction::from_fn_ptr(disable), js_string!("disable"), 2)
            .function(NativeFunction::from_fn_ptr(adopt), js_string!("adopt"), 2)
            .function(NativeFunction::from_fn_ptr(super::style::rule_style), js_string!("style"), 1)
            .function(NativeFunction::from_fn_ptr(block), js_string!("block"), 1)
            .function(NativeFunction::from_fn_ptr(position_try), js_string!("positionTry"), 1)
            .function(NativeFunction::from_fn_ptr(position_try_names), js_string!("positionTryNames"), 0)
            .function(NativeFunction::from_fn_ptr(property_rule), js_string!("propertyRule"), 2)
            .function(NativeFunction::from_fn_ptr(register_property), js_string!("registerProperty"), 5)
            .function(NativeFunction::from_fn_ptr(container), js_string!("container"), 1)
            .function(NativeFunction::from_fn_ptr(scope), js_string!("scope"), 1)
            .build();
        shim.call(&JsValue::undefined(), &[native.into()], ctx).map(drop)
    };
    if let Err(e) = run(ctx) {
        debug_assert!(false, "sheets shim failed: {e}");
    }
}

fn handle(args: &[JsValue], i: usize) -> JsResult<NodeHandle> {
    NodeHandle::from_this(args.get(i).unwrap_or(&JsValue::undefined()))
}

fn str_arg(args: &[JsValue], i: usize, ctx: &mut Context) -> JsResult<String> {
    Ok(args.get(i).cloned().unwrap_or_default().to_string(ctx)?.to_std_string_escaped())
}

pub(crate) fn is_sheet(doc: &Document, id: NodeId) -> bool {
    match doc.tag_name(id) {
        Some("style") => true,
        Some("link") => doc.get_attribute(id, "rel").is_some_and(|r| r.split_ascii_whitespace().any(|t| t.eq_ignore_ascii_case("stylesheet"))),
        _ => false,
    }
}

/// `list(root)`: the `<style>` and `<link rel=stylesheet>` elements below
/// `root` (a document or shadow root), in tree order, not in shadow trees.
fn list(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let h = handle(args, 0)?;
    let ids: Vec<NodeId> = {
        let doc = h.shared.borrow();
        let mut out = Vec::new();
        let mut stack: Vec<NodeId> = doc.children(h.id).into_iter().rev().collect();
        while let Some(id) = stack.pop() {
            if is_sheet(&doc, id) {
                out.push(id);
            }
            stack.extend(doc.children(id).into_iter().rev());
        }
        out
    };
    let nodes = ids.into_iter().map(|id| super::wrap_node(id, ctx).map(JsValue::from)).collect::<JsResult<Vec<_>>>()?;
    Ok(JsArray::from_iter(nodes, ctx).into())
}

/// What a sheet is read from: a `<style>`'s text, a `<link>`'s `href`.
fn source_of(doc: &Document, id: NodeId) -> String {
    if doc.tag_name(id) == Some("link") {
        return doc.get_attribute(id, "href").unwrap_or("").to_string();
    }
    doc.children(id)
        .into_iter()
        .filter_map(|c| match doc.kind(c) {
            NodeKind::Text(t) => Some(t.as_str()),
            _ => None,
        })
        .collect()
}

fn source(_t: &JsValue, args: &[JsValue], _ctx: &mut Context) -> JsResult<JsValue> {
    let h = handle(args, 0)?;
    let s = source_of(&h.shared.borrow(), h.id);
    Ok(JsString::from(s).into())
}

/// `text(el)`: the sheet's rules as text now: what the CSSOM made of them,
/// else the source (a `<link>`'s fetched, `""` when it is not there).
fn text(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let h = handle(args, 0)?;
    let (src, rewritten, link, fallback) = {
        let doc = h.shared.borrow();
        let src = source_of(&doc, h.id);
        let rewritten = doc.cssom().rewritten.get(&h.id).filter(|(s, _)| *s == src).map(|(_, css)| css.to_string());
        // E126-M1: decoded as the page's style pass decodes it.
        let fallback = doc.get_attribute(h.id, "charset").unwrap_or(doc.encoding());
        let fallback = fallback.to_string();
        (src, rewritten, doc.tag_name(h.id) == Some("link"), fallback)
    };
    let css = match (rewritten, link) {
        (Some(css), _) => css,
        (None, false) => src,
        (None, true) => {
            let base = super::loader_and_base(ctx).map(|(_, base)| base);
            let url = base.and_then(|b| b.join(&src).ok());
            let asks = super::csp::asks(&h.shared.borrow(), h.id);
            let el = Some(h.id);
            let got = url.map(|u| super::csp::load(ctx, el, &asks, ("style-src", &u), false));
            match got.and_then(Result::ok) {
                Some((r, _)) if r.blocked_by_nosniff(false) => String::new(),
                Some((r, true)) => {
                    starfish_net::decode_subresource(&r.bytes, r.content_type.as_deref(), &fallback)
                }
                // E145-M3: the rules of another origin's sheet are not the page's to read.
                Some((_, false)) => {
                    let message = "Cannot access rules of a sheet of another origin";
                    return Err(super::interfaces::dom_err(ctx, "SecurityError", message));
                }
                None => String::new(),
            }
        }
    };
    Ok(JsString::from(css).into())
}

fn with_cssom(h: &NodeHandle, f: impl FnOnce(&mut starfish_dom::Cssom, &Document)) {
    let mut doc = h.shared.borrow_mut();
    let mut cssom = doc.cssom().clone();
    f(&mut cssom, &doc);
    doc.set_cssom(cssom);
}

/// `commit(el, [css])`: the sheet's rules are `css` now.
fn commit(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let h = handle(args, 0)?;
    let css = SheetText::new(strings(args, 1, ctx)?);
    with_cssom(&h, |c, doc| {
        c.rewritten.insert(h.id, (source_of(doc, h.id), css));
    });
    Ok(JsValue::undefined())
}

/// E171-M1: `splice(el, at, remove, css?)`: that changed in the rules of the last `commit`.
/// False: there was none.
fn splice(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let h = handle(args, 0)?;
    let at = args.get(1).cloned().unwrap_or_default().to_length(ctx)? as usize;
    let remove = args.get(2).cloned().unwrap_or_default().to_length(ctx)? as usize;
    let css = args.get(3).filter(|c| !c.is_undefined()).map(|_| str_arg(args, 3, ctx)).transpose()?;
    let mut doc = h.shared.borrow_mut();
    let source = source_of(&doc, h.id);
    Ok(doc.splice_sheet(h.id, &source, at, remove, css.as_deref()).into())
}

/// The array of strings that is argument `i`.
fn strings(args: &[JsValue], i: usize, ctx: &mut Context) -> JsResult<Vec<String>> {
    let Some(list) = args.get(i).and_then(JsValue::as_object) else { return Ok(Vec::new()) };
    let list = JsArray::from_object(list.clone())?;
    let mut out = Vec::new();
    for i in 0..list.length(ctx)? {
        out.push(list.get(i, ctx)?.to_string(ctx)?.to_std_string_escaped());
    }
    Ok(out)
}

/// `version(node)`: changes whenever its document does.
fn version(_t: &JsValue, args: &[JsValue], _ctx: &mut Context) -> JsResult<JsValue> {
    Ok((handle(args, 0)?.shared.borrow().mutation_version() as f64).into())
}

/// `scan(css)`: the preludes and bodies (null for a statement) of its top-level rules, by turns.
fn scan(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let css = str_arg(args, 0, ctx)?;
    let rules = scan::rules(&css).into_iter().flat_map(|(prelude, body)| {
        let body = body.map_or(JsValue::null(), |b| JsString::from(b).into());
        [JsString::from(prelude).into(), body]
    });
    Ok(JsArray::from_iter(rules, ctx).into())
}

fn strip_text(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    Ok(JsString::from(scan::strip(&str_arg(args, 0, ctx)?)).into())
}

fn selector(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    Ok(JsString::from(scan::selector(&str_arg(args, 0, ctx)?)).into())
}

/// `disable(el, on)`.
fn disable(_t: &JsValue, args: &[JsValue], _ctx: &mut Context) -> JsResult<JsValue> {
    let h = handle(args, 0)?;
    let on = args.get(1).is_some_and(JsValue::to_boolean);
    with_cssom(&h, |c, _| {
        if on {
            c.disabled.insert(h.id);
        } else {
            c.disabled.remove(&h.id);
        }
    });
    Ok(JsValue::undefined())
}

/// `adopt(root, [css])`: the adopted sheets of a document or shadow root.
fn adopt(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let h = handle(args, 0)?;
    let sheets = strings(args, 1, ctx)?;
    with_cssom(&h, |c, _| {
        if sheets.is_empty() {
            c.adopted.remove(&h.id);
        } else {
            c.adopted.insert(h.id, sheets);
        }
    });
    Ok(JsValue::undefined())
}
/// E204-M5: the name and the condition of each part of the prelude of a `@container`,
/// one after the other; `null` for an invalid one.
fn container(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let text = str_arg(args, 0, ctx)?;
    let Some(list) = starfish_css::parse_container_queries(&text) else {
        return Ok(JsValue::null());
    };
    let out = JsArray::new(ctx)?;
    for q in list {
        let name = q.name.map_or(String::new(), |n| n.1);
        let query = q.condition.map_or(String::new(), |c| c.to_string());
        for s in [name, query] {
            out.push(JsString::from(s.as_str()), ctx)?;
        }
    }
    Ok(out.into())
}

/// E205-M3: where a `@scope` with this prelude begins and ends (`null`: it does not say);
/// `null` for an invalid one.
fn scope(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let text = str_arg(args, 0, ctx)?;
    let Some((roots, limits)) = starfish_css::parse_scope(&text) else {
        return Ok(JsValue::null());
    };
    let js = |t: Option<String>| t.map_or(JsValue::null(), |t| JsString::from(scan::selector(&t)).into());
    Ok(JsArray::from_iter([js(roots), js(limits)], ctx).into())
}

/// `positionTry(text)`: those of a `@position-try` (E227-M4).
fn position_try(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    Ok(JsString::from(super::style::position_try(&str_arg(args, 0, ctx)?)).into())
}

/// `positionTryNames()`: the properties a `@position-try` takes.
fn position_try_names(_t: &JsValue, _args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let names = super::style::STYLE_PROPS.iter().filter(|n| starfish_css::in_position_try(n));
    Ok(JsArray::from_iter(names.map(|n| JsString::from(*n).into()), ctx).into())
}

/// E228-M2: `propertyRule(name, text)`: the name, syntax, inheritance and initial value of an
/// `@property`, or null if it is invalid.
fn property_rule(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let (name, text) = (str_arg(args, 0, ctx)?, str_arg(args, 1, ctx)?);
    let sheet = starfish_css::parse_stylesheet(&format!("@property {name} {{{text}}}"));
    let valid = |p: &&starfish_css::PropertyRule| starfish_style::registered::registration(&p.syntax, p.initial.as_deref()).is_some();
    let Some(p) = sheet.property_rules.first().filter(valid) else { return Ok(JsValue::null()) };
    let text = |s: &str| JsValue::from(JsString::from(s));
    let initial = p.initial.as_deref().map_or(JsValue::null(), text);
    Ok(JsArray::from_iter([text(&p.name), text(&p.syntax), p.inherits.into(), initial], ctx).into())
}

/// `registerProperty(document, name, syntax, inherits, initial)`: '', or the name of the
/// `DOMException` it is refused with.
fn register_property(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let h = handle(args, 0)?;
    let (name, syntax) = (str_arg(args, 1, ctx)?, str_arg(args, 2, ctx)?);
    let inherits = args.get(3).is_some_and(JsValue::to_boolean);
    let initial = args.get(4).filter(|v| !v.is_undefined()).map(|_| str_arg(args, 4, ctx)).transpose()?;
    if !name.starts_with("--") || name == "--" || starfish_style::registered::registration(&syntax, initial.as_deref()).is_none() {
        return Ok(js_string!("SyntaxError").into());
    }
    let mut known = false;
    with_cssom(&h, |c, _| {
        known = c.registered.iter().any(|p| p.name == name);
        if !known {
            c.registered.push(starfish_dom::RegisteredProperty { name, syntax, inherits, initial });
        }
    });
    Ok(if known { js_string!("InvalidModificationError") } else { js_string!("") }.into())
}

/// `block(text, font)`: declarations as a declaration block keeps them; `font`: those of
/// an `@font-face`.
fn block(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let text = str_arg(args, 0, ctx)?;
    Ok(JsString::from(super::style::normalize_block(&text, args.get(1).is_some_and(JsValue::to_boolean))).into())
}
