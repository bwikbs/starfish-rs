//! E52-M3: `DOMParser` + `XMLSerializer`.
//!
//! - `new DOMParser().parseFromString(html, "text/html")` parses `html` into a
//!   document of its own and imports it into the shown document's arena,
//!   without a parent: it does not render.
//! - `new XMLSerializer().serializeToString(node)` reuses the existing HTML
//!   serializer (`Document::outer_html`) to produce the node's markup.
//!
//! Both classes are constructible (`new`) but carry no native data — all the
//! work lives in their single method.

use boa_engine::class::{Class, ClassBuilder};
use boa_engine::{Context, Finalize, JsData, JsNativeError, JsResult, JsValue, Trace};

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
fn parse_from_string(_this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let text = arg_str(args, 0, ctx)?;
    let ty = arg_str(args, 1, ctx)?;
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
        starfish_html::parse(&text)
    };
    let id = super::document::detached_document(&doc, ctx)?;
    if xml {
        super::document::is_xml(ctx, id, ty, "Document");
    }
    super::resource::parsed(ctx, id); // E143-M1
    Ok(wrap_node(id, ctx)?.into())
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

/// `serializer.serializeToString(node)` — reuse the HTML serializer
/// (`Document::outer_html`) to produce the node's markup. Non-node arg throws.
fn serialize_to_string(_this: &JsValue, args: &[JsValue], _ctx: &mut Context) -> JsResult<JsValue> {
    let node = args
        .first()
        .and_then(|v| v.as_object())
        .and_then(|o| o.downcast_ref::<NodeHandle>().map(|h| h.clone()))
        .ok_or_else(|| JsNativeError::typ().with_message("serializeToString requires a node"))?;
    let s = node.shared.borrow().outer_html(node.id);
    Ok(boa_engine::JsString::from(s).into())
}
