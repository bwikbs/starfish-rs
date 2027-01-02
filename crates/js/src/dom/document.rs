//! `document`-only members on the shared `Node` class. These are meaningful on
//! the `NodeKind::Document` root (the `document` global); on other nodes they
//! simply operate from that node as the search root, which is harmless for the
//! one-shot use here. Traversal is a document-order DFS over the arena.

use boa_engine::class::ClassBuilder;
use boa_engine::object::ObjectInitializer;
use boa_engine::{Context, JsResult, JsString, JsValue, NativeFunction};
use starfish_dom::{Doctype, Document, DocumentMode, NodeId, NodeKind};

use super::node::{arg_str, nodes_to_array, text_content};
use super::select::{matches_selector, selector_arg, selectors_or_throw};
use super::{accessor, method, wrap_node, wrap_opt, NodeHandle};

pub(crate) fn init(class: &mut ClassBuilder<'_>) {
    method(class, "getElementById", 1, get_element_by_id);
    method(class, "querySelector", 1, query_selector);
    method(class, "querySelectorAll", 1, query_selector_all);
    method(class, "getElementsByTagName", 1, get_elements_by_tag_name);
    method(
        class,
        "getElementsByClassName",
        1,
        get_elements_by_class_name,
    );
    method(class, "getElementsByName", 1, get_elements_by_name); // E57-M2
    method(class, "createElement", 1, create_element);
    method(class, "createTextNode", 1, create_text_node);
    method(class, "createDocumentFragment", 0, create_document_fragment); // E63-M2
    accessor(class, "body", get_body, None);
    accessor(class, "head", get_head, None); // E88-M6
    accessor(class, "documentElement", get_document_element, None);
    accessor(class, "contentType", get_content_type, None);
    accessor(class, "title", get_title, Some(set_title)); // E107-M4: setter
    method(class, "createRange", 0, create_range); // E57-M3
    accessor(class, "activeElement", get_active_element, None); // E81-M2
    method(class, "hasFocus", 0, |_t, _a, _ctx| Ok(true.into())); // E81-M2
    accessor(class, "location", get_location, Some(set_location)); // E81-M2
    accessor(class, "cookie", get_cookie, Some(set_cookie)); // E86-M3
    accessor(class, "compatMode", get_compat_mode, None); // E91-M5
    for name in ["characterSet", "charset", "inputEncoding"] {
        accessor(class, name, get_character_set, None); // E98-M2
    }
    accessor(class, "doctype", get_doctype, None); // E91-M5
    accessor(class, "publicId", get_public_id, None); // E91-M5
    accessor(class, "systemId", get_system_id, None); // E91-M5
    accessor(class, "currentScript", super::script::current, None); // E95-M6
    accessor(class, "implementation", get_implementation, None); // E96-M2
    accessor(class, "ownerDocument", get_owner_document, None); // E96-M2
    accessor(class, "defaultView", get_default_view, None); // E96-M2
}

/// E96-M2: `document.defaultView` — `window` for the main document, else null.
fn get_default_view(this: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let h = NodeHandle::from_this(this)?;
    let main = h.id == h.shared.borrow().root();
    Ok(if main {
        ctx.realm().global_this().clone().into()
    } else {
        JsValue::null()
    })
}

/// E96-M2: `node.ownerDocument` — the `Document` at the top of the node's tree
/// (null on a document); a detached node belongs to the main `document`,
/// E198-M1: or to the created one whose it is (`DomState::owners`).
fn get_owner_document(this: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let h = NodeHandle::from_this(this)?;
    let owner = {
        let doc = h.shared.borrow();
        let own = matches!(doc.kind(h.id), NodeKind::Document);
        (!own).then(|| super::node_document(ctx, &doc, h.id))
    };
    wrap_opt(owner, ctx)
}

/// E96-M2: `document.implementation` — a fresh `DOMImplementation`-like object.
/// shortcut: a new object per access (`===` fails), cache it if a page compares.
fn get_implementation(_t: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let mut init = ObjectInitializer::new(ctx);
    for (name, len, f) in [
        (
            "createHTMLDocument",
            0,
            create_html_document as super::NativeFn,
        ),
        ("createDocument", 2, create_document),
        ("createDocumentType", 3, create_document_type),
        ("hasFeature", 0, |_t, _a, _ctx| Ok(true.into())),
    ] {
        init.function(NativeFunction::from_fn_ptr(f), JsString::from(name), len);
    }
    Ok(init.build().into())
}

/// Import `src`'s root into the main arena as a detached `Document` node, so
/// `body` / `head` / `createElement` / `querySelector` work scoped to it and
/// nothing renders.
pub(crate) fn detached_document(src: &Document, ctx: &mut Context) -> JsResult<NodeId> {
    let shared = super::doc_state_shared(ctx)?;
    let id = shared.borrow_mut().import_subtree(src, src.root());
    if let Some(s) = ctx.realm().host_defined().get::<super::DomState>() {
        s.owners.borrow_mut().get_or_insert_default(); // E198-M1
    }
    Ok(id)
}

/// E157-M3: document `id` is one of XML, of type `ty`; before it is wrapped.
pub(crate) fn is_xml(ctx: &Context, id: NodeId, ty: String, interface: &'static str) {
    if let Some(s) = ctx.realm().host_defined().get::<super::DomState>() {
        s.xml_docs.borrow_mut().insert(id.index(), (ty, interface));
    }
}

/// `document.contentType`.
fn get_content_type(this: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let h = NodeHandle::from_this(this)?;
    let doc = h.shared.borrow();
    if h.id == doc.root() {
        return Ok(js_str(doc.content_type())); // E198-M2
    }
    Ok(js_str(&xml_type(&h, ctx).unwrap_or_else(|| "text/html".into())))
}

fn xml_type(h: &NodeHandle, ctx: &Context) -> Option<String> {
    let host = ctx.realm().host_defined();
    super::interfaces::xml_type(host.get::<super::DomState>()?, &h.shared.borrow(), h.id)
}

/// E96-M2: `createHTMLDocument(title?)` → doctype + `<html><head>[<title>]<body>`.
fn create_html_document(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let title = match args.first() {
        Some(v) if !v.is_undefined() => Some(v.to_string(ctx)?.to_std_string_escaped()),
        _ => None,
    };
    let src = starfish_html::parse(match title {
        Some(_) => "<!DOCTYPE html><title></title>",
        None => "<!DOCTYPE html>",
    });
    let id = detached_document(&src, ctx)?;
    if let Some(title) = title {
        let shared = super::doc_state_shared(ctx)?;
        let mut doc = shared.borrow_mut();
        let el = descendants(&doc, id)
            .find(|&n| doc.tag_name(n) == Some("title"));
        if let Some(el) = el {
            let text = doc.create_text(&title);
            doc.append_child(el, text);
        }
    }
    Ok(wrap_node(id, ctx)?.into())
}

/// E96-M2: `createDocument(ns, qualifiedName, doctype?)` → an empty document
/// with the doctype and a root element when given.
fn create_document(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    if args.len() < 2 {
        return Err(super::type_err("createDocument: 2 arguments required"));
    }
    let doctype = args.get(2).filter(|v| !v.is_null_or_undefined());
    let node = doctype.map(|_| super::node::arg_node(args, 2)).transpose()?;
    if node.is_some_and(|n| !matches!(n.shared.borrow().kind(n.id), NodeKind::Doctype(_))) {
        return Err(super::type_err("createDocument: parameter 3 is not of type 'DocumentType'"));
    }
    let qname = match args.get(1) {
        Some(v) if !v.is_null() => v.to_string(ctx)?.to_std_string_escaped(),
        _ => String::new(),
    };
    let ns = super::members::ns_arg(args, 0, ctx)?;
    if !qname.is_empty() {
        super::members::validate_and_extract(&ns, &qname, super::members::is_element_name)
            .map_err(|e| super::interfaces::dom_err(ctx, e, "Invalid qualified name."))?;
    }
    crate::frames::adopt(ctx, args.get(2))?; // E146-M1
    let doctype = args
        .get(2)
        .and_then(|v| v.as_object())
        .and_then(|o| o.downcast_ref::<NodeHandle>().map(|h| h.id));
    let id = detached_document(&Document::new(), ctx)?;
    let shared = super::doc_state_shared(ctx)?;
    {
        let mut doc = shared.borrow_mut();
        if let Some(dt) = doctype {
            doc.append_child(id, dt);
        }
        if !qname.is_empty() {
            let el = doc.create_element_ns(&qname);
            doc.set_namespace(el, &ns);
            doc.append_child(id, el);
        }
    }
    let ty = match ns.as_str() {
        super::interfaces::XHTML_NS => "application/xhtml+xml",
        super::interfaces::SVG_NS => "image/svg+xml",
        _ => "application/xml",
    };
    is_xml(ctx, id, ty.into(), "XMLDocument"); // E157-M3
    Ok(wrap_node(id, ctx)?.into())
}

/// E96-M2: `createDocumentType(name, publicId, systemId)`. E123-M3: with
/// its identifiers.
fn create_document_type(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    if args.len() < 3 {
        return Err(super::type_err("createDocumentType: 3 arguments required"));
    }
    let name = arg_str(args, 0, ctx)?;
    // E232-M1: DOM "valid doctype name".
    if name.contains([' ', '\t', '\n', '\r', '\x0c', '\0', '>']) {
        return Err(super::interfaces::dom_err(ctx, "InvalidCharacterError", "The name is not valid."));
    }
    let (public_id, system_id) = (arg_str(args, 1, ctx)?, arg_str(args, 2, ctx)?);
    let shared = super::doc_state_shared(ctx)?;
    let id = shared.borrow_mut().create_doctype(&name);
    if let NodeKind::Doctype(d) = &mut shared.borrow_mut().node_mut(id).kind {
        (d.name, d.public_id, d.system_id) = (name, public_id, system_id);
    }
    Ok(wrap_node(id, ctx)?.into())
}

/// E91-M5: `document.compatMode` — "BackCompat" in quirks mode, else
/// "CSS1Compat" (limited-quirks included).
fn get_compat_mode(this: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let h = NodeHandle::from_this(this)?;
    let parsed = ctx.realm().host_defined().get::<super::DomState>().and_then(|s| s.parsed_docs.borrow().get(&h.id.index()).map(|d| d.1)); // E232-M3
    let quirks = parsed.unwrap_or_else(|| h.shared.borrow().mode()) == DocumentMode::Quirks;
    Ok(js_str(if quirks { "BackCompat" } else { "CSS1Compat" }))
}

/// E98-M2: `document.characterSet` (and its aliases `charset`,
/// `inputEncoding`).
fn get_character_set(this: &JsValue, _a: &[JsValue], _ctx: &mut Context) -> JsResult<JsValue> {
    let h = NodeHandle::from_this(this)?;
    let doc = h.shared.borrow();
    // E198-M1: a document a script made is of UTF-8.
    Ok(js_str(if h.id == doc.root() { doc.encoding() } else { "UTF-8" }))
}

/// E91-M5: `document.doctype` — the doctype child of the document, else null.
fn get_doctype(this: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let h = NodeHandle::from_this(this)?;
    let dt = {
        let doc = h.shared.borrow();
        doc.children(h.id)
            .into_iter()
            .find(|&n| matches!(doc.kind(n), NodeKind::Doctype(_)))
    };
    wrap_opt(dt, ctx)
}

fn get_public_id(this: &JsValue, _a: &[JsValue], _ctx: &mut Context) -> JsResult<JsValue> {
    doctype_field(this, |d| &d.public_id)
}

fn get_system_id(this: &JsValue, _a: &[JsValue], _ctx: &mut Context) -> JsResult<JsValue> {
    doctype_field(this, |d| &d.system_id)
}

/// E91-M5: a doctype node's identifier; `undefined` on other nodes.
fn doctype_field(this: &JsValue, f: fn(&Doctype) -> &String) -> JsResult<JsValue> {
    let h = NodeHandle::from_this(this)?;
    let doc = h.shared.borrow();
    Ok(match doc.kind(h.id) {
        NodeKind::Doctype(d) => js_str(f(d)),
        _ => JsValue::undefined(),
    })
}

fn js_str(s: &str) -> JsValue {
    JsString::from(s).into()
}

/// E145-M2: a sandboxed document without its origin has no cookies (HTML §3.1.4).
fn cookies_allowed(ctx: &mut Context) -> JsResult<()> {
    if super::csp::policies(ctx).sandboxed("allow-same-origin") {
        let message = "The document is sandboxed and lacks the 'allow-same-origin' flag.";
        return Err(super::interfaces::dom_err(ctx, "SecurityError", message));
    }
    Ok(())
}

/// E143-M1: whether it is a document no window shows, which has no cookies.
fn averse(this: &JsValue) -> JsResult<bool> {
    let h = NodeHandle::from_this(this)?;
    let root = h.shared.borrow().root();
    Ok(h.id != root)
}

/// E86-M3: `document.cookie` — the loader's cookies for the document URL ("" with
/// no loader).
fn get_cookie(this: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    if averse(this)? {
        return Ok(js_str(""));
    }
    cookies_allowed(ctx)?;
    let url = super::navigation::current_url(ctx);
    let cookies = super::loader_and_base(ctx)
        .map(|(loader, _)| loader.cookies(&url))
        .unwrap_or_default();
    Ok(JsString::from(cookies).into())
}

/// `document.cookie = "a=1; path=/"` hands one cookie to the loader (dropped with
/// no loader).
fn set_cookie(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    if averse(this)? {
        return Ok(JsValue::undefined());
    }
    cookies_allowed(ctx)?;
    let cookie = arg_str(args, 0, ctx)?;
    let url = super::navigation::current_url(ctx);
    if let Some((loader, _)) = super::loader_and_base(ctx) {
        loader.set_cookie(&url, &cookie);
    }
    Ok(JsValue::undefined())
}

/// E81-M2: `document.activeElement` — the embedder-written focus, else `body`.
fn get_active_element(this: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let focus = NodeHandle::from_this(this)?.shared.borrow().interaction().focus;
    match focus {
        Some(id) => wrap_opt(Some(id), ctx),
        None => get_body(this, _a, ctx),
    }
}

/// E81-M2: `document.location` aliases the global `location`.
fn get_location(this: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let h = NodeHandle::from_this(this)?;
    if h.id != h.shared.borrow().root() {
        return Ok(JsValue::null()); // E198-M1: a document in no window
    }
    ctx.global_object().get(boa_engine::js_string!("location"), ctx)
}

fn set_location(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    super::navigation::navigate(ctx, args)
}

/// E57-M3: `document.createRange()`.
fn create_range(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    super::range::create_range(_t, args, ctx)
}

/// The nodes below `root` in document order.
pub(crate) fn descendants(doc: &Document, root: NodeId) -> impl Iterator<Item = NodeId> + '_ {
    let mut at = root;
    std::iter::from_fn(move || {
        let mut next = doc.first_child(at);
        while next.is_none() && at != root {
            next = doc.next_sibling(at);
            if next.is_none() {
                at = doc.parent(at)?;
            }
        }
        at = next?;
        Some(at)
    })
}

/// The first element below `h` that matches `sel`, or all of them. `:scope`
/// is `h`, or the root element for a document.
fn select(ctx: &mut Context, h: &NodeHandle, sel: &str, all: bool) -> JsResult<Vec<NodeId>> {
    // E146-M2: `#id` alone. (Quirks mode ignores its case.)
    let document = h.id == h.shared.borrow().root();
    if let Some(id) = sel.strip_prefix('#').filter(|_| document) {
        let plain = id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
            && id.bytes().next().is_some_and(|b| !b.is_ascii_digit());
        if plain && h.shared.borrow().mode() != DocumentMode::Quirks {
            return Ok(super::html::by_id(ctx, h, id, all));
        }
    }
    let selectors = selectors_or_throw(sel, ctx)?; // E96-M2
    let doc = h.shared.borrow();
    let found = descendants(&doc, h.id).filter(|&n| {
        doc.tag_name(n).is_some() && selectors.iter().any(|s| matches_selector(&doc, n, s))
    });
    let found = || found.take(if all { usize::MAX } else { 1 }).collect();
    Ok(match doc.tag_name(h.id) {
        Some(_) => starfish_style::with_scope(h.id, found),
        None => found(),
    })
}

fn get_element_by_id(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let h = NodeHandle::from_this(this)?;
    let want = arg_str(args, 0, ctx)?;
    if want.is_empty() {
        return Ok(JsValue::null()); // E107-M4: `id=""` never matches
    }
    wrap_opt(super::html::by_id(ctx, &h, &want, false).pop(), ctx) // E146-M2
}

fn query_selector(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let h = NodeHandle::from_this(this)?;
    let sel = selector_arg(args, ctx)?;
    wrap_opt(select(ctx, &h, &sel, false)?.pop(), ctx)
}

fn query_selector_all(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let h = NodeHandle::from_this(this)?;
    let sel = selector_arg(args, ctx)?;
    let found = select(ctx, &h, &sel, true)?;
    super::live::fixed(&found, ctx) // E146-M8
}

fn get_elements_by_tag_name(
    this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> JsResult<JsValue> {
    let h = NodeHandle::from_this(this)?;
    let tag = arg_str(args, 0, ctx)?;
    let lower = tag.to_ascii_lowercase();
    // E107-M4: HTML elements match the lowercased name, others the exact
    // qualified name.
    let mut ids: Vec<NodeId> = {
        let doc = h.shared.borrow();
        let fits = |t: &str| tag == "*" || t == tag || t == lower;
        descendants(&doc, h.id).filter(|&n| doc.tag_name(n).is_some_and(fits)).collect()
    };
    let xml = xml_type(&h, ctx).is_some(); // E157-M3
    if tag != "*" && tag != lower {
        ids.retain(|&n| {
            let t = h.shared.borrow().tag_name(n).unwrap_or_default().to_string();
            let el = NodeHandle { shared: h.shared.clone(), id: n };
            match super::members::element_names(ctx, &el).0 == super::interfaces::XHTML_NS && !xml {
                true => t == lower,
                false => t == tag,
            }
        });
    }
    nodes_to_array(&ids, ctx)
}

fn get_elements_by_class_name(
    this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> JsResult<JsValue> {
    let h = NodeHandle::from_this(this)?;
    let want = arg_str(args, 0, ctx)?;
    let want: Vec<&str> = want.split_ascii_whitespace().collect();
    let ids: Vec<NodeId> = {
        let doc = h.shared.borrow();
        let quirks = h.id == doc.root() && doc.mode() == DocumentMode::Quirks;
        let fits = |class: &str| {
            // E198-M1: in quirks mode the case does not count.
            let same = |c: &str, w: &str| if quirks { c.eq_ignore_ascii_case(w) } else { c == w };
            want.iter().all(|w| class.split_ascii_whitespace().any(|c| same(c, w)))
        };
        descendants(&doc, h.id)
            .filter(|&n| !want.is_empty() && doc.get_attribute(n, "class").is_some_and(fits))
            .collect()
    };
    nodes_to_array(&ids, ctx)
}

/// E57-M2: `document.getElementsByName(name)` → elements whose `name`
/// attribute equals `name`, in document order.
fn get_elements_by_name(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let h = NodeHandle::from_this(this)?;
    let want = arg_str(args, 0, ctx)?;
    let ids: Vec<NodeId> = {
        let doc = h.shared.borrow();
        descendants(&doc, h.id)
            .filter(|&n| doc.tag_name(n).is_some() && doc.get_attribute(n, "name") == Some(&want))
            .collect()
    };
    nodes_to_array(&ids, ctx)
}

/// E144-M2: the `is` of `createElement`'s options.
pub(crate) fn is_option(options: Option<&JsValue>, ctx: &mut Context) -> JsResult<String> {
    match options.and_then(JsValue::as_object) {
        Some(o) => match o.get(boa_engine::js_string!("is"), ctx)? {
            v if v.is_undefined() => Ok(String::new()),
            v => Ok(v.to_string(ctx)?.to_std_string_escaped()),
        },
        None => Ok(String::new()),
    }
}

fn create_element(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let h = NodeHandle::from_this(this)?;
    let tag = arg_str(args, 0, ctx)?;
    // E107-M4: invalid names throw; a defined custom element runs its constructor.
    if !super::members::is_element_name(&tag) {
        return Err(super::interfaces::dom_err(
            ctx,
            "InvalidCharacterError",
            "The tag name provided is not a valid name.",
        ));
    }
    let is = is_option(args.get(1), ctx)?; // E144-M2
    let xml = xml_type(&h, ctx);
    let ns = if xml.as_ref().is_some_and(|t| t != "application/xhtml+xml") { "" } else { super::interfaces::XHTML_NS };
    if super::custom_elements::active(ctx) && h.id == h.shared.borrow().root() && !ns.is_empty() {
        let local = tag.to_ascii_lowercase();
        if let Some(el) = super::custom_elements::create_defined(&local, &is, ctx) {
            return Ok(el.into());
        }
    }
    // E157-M3: in a document of XML the case stays, and only XHTML's are of HTML.
    let id = match xml {
        Some(_) => h.shared.borrow_mut().create_element_ns(&tag),
        None => h.shared.borrow_mut().create_element(&tag),
    };
    super::custom_elements::set_is(ctx, id, &is);
    super::members::note_element_ns(ctx, id, ns);
    if let Some(s) = ctx.realm().host_defined().get::<super::DomState>().filter(|_| tag.contains(':')) {
        s.unprefixed.borrow_mut().insert(id.index());
    }
    super::script::created(ctx, &h.shared.borrow(), id); // E95-M6
    super::set_owner(ctx, id, h.id);
    Ok(wrap_node(id, ctx)?.into())
}

fn create_text_node(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let h = NodeHandle::from_this(this)?;
    let data = arg_str(args, 0, ctx)?;
    let id = h.shared.borrow_mut().create_text(&data);
    super::set_owner(ctx, id, h.id);
    Ok(wrap_node(id, ctx)?.into())
}

/// E63-M2: `document.createDocumentFragment()` → a detached fragment node.
fn create_document_fragment(this: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let h = NodeHandle::from_this(this)?;
    let id = h.shared.borrow_mut().create_document_fragment();
    super::set_owner(ctx, id, h.id);
    Ok(wrap_node(id, ctx)?.into())
}

fn get_body(this: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    first_tag(this, "body", ctx)
}

fn get_head(this: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    first_tag(this, "head", ctx)
}

fn get_document_element(this: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let h = NodeHandle::from_this(this)?;
    let root = {
        let doc = h.shared.borrow();
        let root = doc.children(h.id).into_iter().find(|&n| doc.tag_name(n).is_some());
        root
    };
    wrap_opt(root, ctx)
}

fn first_tag(this: &JsValue, tag: &str, ctx: &mut Context) -> JsResult<JsValue> {
    let h = NodeHandle::from_this(this)?;
    let found = {
        let doc = h.shared.borrow();
        let found = descendants(&doc, h.id).find(|&n| doc.tag_name(n) == Some(tag));
        found
    };
    wrap_opt(found, ctx)
}

fn get_title(this: &JsValue, _a: &[JsValue], _ctx: &mut Context) -> JsResult<JsValue> {
    let h = NodeHandle::from_this(this)?;
    let doc = h.shared.borrow();
    let title = descendants(&doc, h.id)
        .find(|&n| doc.tag_name(n) == Some("title"))
        .map(|n| text_content(&doc, n))
        .unwrap_or_default();
    // E107-M4: strip and collapse ASCII white space.
    let title = super::members::collapse_ws(&title);
    Ok(JsString::from(title).into())
}

/// E107-M4: `document.title = s` replaces the `<title>`'s children (adding a
/// `<title>` to `<head>` when there is none).
fn set_title(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let h = NodeHandle::from_this(this)?;
    let s = arg_str(args, 0, ctx)?;
    let (title, removed, added) = {
        let mut doc = h.shared.borrow_mut();
        let found = descendants(&doc, h.id)
            .find(|&n| doc.tag_name(n) == Some("title"));
        let title = match found {
            Some(t) => t,
            None => {
                let Some(head) = descendants(&doc, h.id)
                    .find(|&n| doc.tag_name(n) == Some("head"))
                else {
                    return Ok(JsValue::undefined());
                };
                let t = doc.create_element("title");
                doc.append_child(head, t);
                t
            }
        };
        let removed = doc.children(title);
        for &c in &removed {
            doc.detach(c);
        }
        let mut added = Vec::new();
        if !s.is_empty() {
            let t = doc.create_text(&s);
            doc.append_child(title, t);
            added.push(t);
        }
        (title, removed, added)
    };
    super::observer::record_childlist(ctx, title, added, removed);
    Ok(JsValue::undefined())
}
