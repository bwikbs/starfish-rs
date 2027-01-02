//! E52-M3: `DOMParser` + `XMLSerializer`.
//!
//! - `new DOMParser().parseFromString(html, "text/html")` parses `html` into a
//!   document of its own and imports it into the shown document's arena,
//!   without a parent: it does not render.
//! - `new XMLSerializer().serializeToString(node)` gives the node as
//!   XML (`xml.rs`, E198-M4).
//!
//! Both classes are constructible (`new`) but carry no native data — all the
//! work lives in their single method.

use boa_engine::class::{Class, ClassBuilder};
use boa_engine::{js_string, Context, Finalize, JsData, JsNativeError, JsResult, JsValue, Trace};

use super::node::arg_str;
use super::{method, wrap_node, NodeHandle};

// --- DOMParser ---------------------------------------------------------------

/// `DOMParser` — its only method is `parseFromString`. No instance state.
#[derive(Trace, Finalize, JsData)]
pub(crate) struct DomParser;

impl Class for DomParser {
    const NAME: &'static str = "DOMParser";
    const LENGTH: usize = 0;

    fn data_constructor(_nt: &JsValue, _args: &[JsValue], _ctx: &mut Context) -> JsResult<Self> {
        Ok(DomParser)
    }

    fn init(class: &mut ClassBuilder<'_>) -> JsResult<()> {
        method(class, "parseFromString", 2, parse_from_string);
        Ok(())
    }
}

/// `parser.parseFromString(text, type)`: the parsed document, imported into the
/// shown document's arena without a parent.
fn parse_from_string(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let text = arg_str(args, 0, ctx)?;
    let ty = arg_str(args, 1, ctx)?;
    // E232-M3: it is of the window that the parser is of, not of that of the method.
    let own = this.as_object().map(|o| crate::frames::home(&o, ctx)).filter(|r| r != ctx.realm());
    let own = own.map(|r| crate::frames::enter(ctx, r));
    let made = document_of(text, ty, false, ctx);
    if let Some(old) = own {
        crate::frames::leave(ctx, old);
    }
    made
}

/// E230-M1: `Document.parseHTMLUnsafe(html)`: with declarative shadow roots.
pub(crate) fn parse_unsafe(_this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    document_of(arg_str(args, 0, ctx)?, "text/html".into(), true, ctx)
}

fn document_of(text: String, ty: String, shadows: bool, ctx: &mut Context) -> JsResult<JsValue> {
    let xml = match ty.as_str() {
        "text/xml" | "application/xml" | "application/xhtml+xml" | "image/svg+xml" => true,
        "text/html" => false,
        _ => return Err(super::type_err("The type is not one that can be parsed.")),
    };
    // E157-M3: what is not well-formed gives a document that says so (HTML §8.5.1).
    let doc = if xml {
        starfish_html::try_parse_xml(&text).unwrap_or_else(|why| {
            let mut doc = starfish_dom::Document::new();
            let (el, why) = (doc.create_element_ns("parsererror"), doc.create_text(&format!("error: {why}")));
            doc.set_namespace(el, "http://www.mozilla.org/newlayout/xml/parsererror.xml");
            doc.append_child(el, why);
            doc.append_child(doc.root(), el);
            doc
        })
    } else {
        starfish_html::parse_in_mode(&text, None, starfish_dom::DocumentMode::Quirks, false, shadows)
    };
    let id = super::document::detached_document(&doc, ctx)?;
    if xml {
        super::document::is_xml(ctx, id, ty, "Document");
    }
    super::resource::parsed(ctx, id); // E143-M1
    let made = wrap_node(id, ctx)?;
    // E198-M1: it has the URL of the page.
    let page = ctx.global_object().get(js_string!("document"), ctx)?;
    if let Some(page) = page.as_object() {
        let url = page.get(js_string!("URL"), ctx)?;
        let text = url.to_string(ctx)?.to_std_string_escaped();
        if let Some(s) = ctx.realm().host_defined().get::<super::DomState>() {
            let mode = if xml { starfish_dom::DocumentMode::NoQuirks } else { doc.mode() };
            s.parsed_docs.borrow_mut().insert(id.index(), (text, mode));
        }
        made.create_data_property(js_string!("URL"), url, ctx)?;
    }
    Ok(made.into())
}

// --- XMLSerializer -----------------------------------------------------------

/// `XMLSerializer` — its only method is `serializeToString`. No instance state.
#[derive(Trace, Finalize, JsData)]
pub(crate) struct XmlSerializer;

impl Class for XmlSerializer {
    const NAME: &'static str = "XMLSerializer";
    const LENGTH: usize = 0;

    fn data_constructor(_nt: &JsValue, _args: &[JsValue], _ctx: &mut Context) -> JsResult<Self> {
        Ok(XmlSerializer)
    }

    fn init(class: &mut ClassBuilder<'_>) -> JsResult<()> {
        method(class, "serializeToString", 1, serialize_to_string);
        Ok(())
    }
}

/// `serializer.serializeToString(node)`: the node as XML. Non-node arg throws.
fn serialize_to_string(_this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let object = args.first().and_then(JsValue::as_object).filter(|o| !o.is::<NodeHandle>());
    if let Some(o) = object {
        if o.get(js_string!("__sf_name"), ctx)?.is_string() {
            return Ok(js_string!("").into()); // E232-M3: an `Attr`
        }
    }
    let node = args
        .first()
        .and_then(|v| v.as_object())
        .and_then(|o| o.downcast_ref::<NodeHandle>().map(|h| h.clone()))
        .ok_or_else(|| JsNativeError::typ().with_message("serializeToString requires a node"))?;
    let s = super::xml::serialize(ctx, &node);
    Ok(boa_engine::JsString::from(s).into())
}
