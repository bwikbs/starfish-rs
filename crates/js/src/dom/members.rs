//! E107-M4: IDL members that live on one interface's prototype (installed by
//! `interfaces::install` after the shim built the prototypes): `CharacterData`
//! data methods, `Text.splitText`, `DocumentType` fields, `Element` namespace
//! members (`*AttributeNS`, `localName`, `getElementsByTagNameNS`),
//! `Document.createComment` / `createElementNS` / `importNode` / `adoptNode`,
//! `Node.getRootNode` / `isEqualNode` / `isSameNode` / `normalize`, and the
//! `HTMLElement` members `hidden`, `tabIndex`, `click()`, `innerText`, `title`,
//! `lang`, `dir`, `accessKey`.

use boa_engine::object::builtins::JsArray;
use boa_engine::object::{FunctionObjectBuilder, ObjectInitializer};
use boa_engine::property::{PropertyDescriptor, PropertyKey};
use boa_engine::{js_string, Context, JsObject, JsResult, JsString, JsValue, Source};
use starfish_dom::{Document, NodeId, NodeKind};

use super::interfaces::{
    dom_err, element_ns, proto, split_qname, SVG_NS, XHTML_NS, XMLNS_NS, XML_NS,
};
use super::node::{arg_str, nodes_to_array};
use super::{wrap_node, DomState, NativeFn, NodeHandle};

type Accessor = (&'static str, NativeFn, Option<NativeFn>);

// E101-M4: `pub(crate)` (and `attr_get` / `attr_set`), for `editing`.
pub(crate) fn define(
    ctx: &mut Context,
    iface: &str,
    methods: &[(&str, usize, NativeFn)],
    accessors: &[Accessor],
) -> JsResult<()> {
    let Some(p) = proto(ctx, iface) else {
        return Ok(());
    };
    let realm = ctx.realm().clone();
    for &(name, len, f) in methods {
        let func = FunctionObjectBuilder::new(&realm, super::on_this(f))
            .name(JsString::from(name))
            .length(len)
            .build();
        p.define_property_or_throw(
            JsString::from(name),
            PropertyDescriptor::builder()
                .value(func)
                .writable(true)
                .enumerable(true)
                .configurable(true),
            ctx,
        )?;
    }
    for &(name, get, set) in accessors {
        let mut d = PropertyDescriptor::builder()
            .get(FunctionObjectBuilder::new(&realm, super::on_this(get)).build())
            .enumerable(true)
            .configurable(true);
        if let Some(set) = set {
            d = d.set(FunctionObjectBuilder::new(&realm, super::on_this(set)).build());
        }
        p.define_property_or_throw(JsString::from(name), d, ctx)?;
    }
    Ok(())
}

pub(crate) fn install(ctx: &mut Context) -> JsResult<()> {
    define(
        ctx,
        "CharacterData",
        &[
            ("substringData", 2, substring_data),
            ("appendData", 1, append_data),
            ("insertData", 2, insert_data),
            ("deleteData", 2, delete_data),
            ("replaceData", 3, replace_data),
        ],
        &[
            ("data", get_data, Some(set_data)),
            ("length", get_length, None),
        ],
    )?;
    {
        use super::resource as img; // E108-M1
        define(
            ctx,
            "HTMLImageElement",
            &[],
            &[
                ("complete", img::get_complete, None),
                ("naturalWidth", img::get_natural_width, None),
                ("naturalHeight", img::get_natural_height, None),
                ("currentSrc", img::get_current_src, None),
                ("width", img::get_width, Some(img::set_width)),
                ("height", img::get_height, Some(img::set_height)),
            ],
        )?;
    }
    {
        use super::resource as img; // E143-M1: as an image, for `type=image`
        define(
            ctx,
            "HTMLInputElement",
            &[],
            &[
                ("width", img::get_width, Some(img::set_width)),
                ("height", img::get_height, Some(img::set_height)),
            ],
        )?;
    }
    define(
        ctx,
        "Text",
        &[("splitText", 1, split_text)],
        &[("wholeText", get_whole_text, None)],
    )?;
    define(ctx, "ProcessingInstruction", &[], &[("target", get_pi_target, None)])?; // E110-M1
    define(
        ctx,
        "DocumentType",
        &[],
        &[
            ("name", get_doctype_name, None),
            ("publicId", get_doctype_public, None),
            ("systemId", get_doctype_system, None),
        ],
    )?;
    define(
        ctx,
        "Element",
        &[
            ("getAttributeNS", 2, get_attribute_ns),
            ("setAttributeNS", 3, set_attribute_ns),
            ("removeAttributeNS", 2, remove_attribute_ns),
            ("hasAttributeNS", 2, has_attribute_ns),
            ("hasAttributes", 0, has_attributes),
            ("getElementsByTagNameNS", 2, get_elements_by_tag_name_ns),
        ],
        &[
            ("namespaceURI", get_namespace_uri, None),
            ("prefix", get_prefix, None),
            ("localName", get_local_name, None),
        ],
    )?;
    define(
        ctx,
        "Document",
        &[
            ("createComment", 1, create_comment),
            ("createProcessingInstruction", 2, create_processing_instruction),
            ("createElementNS", 2, create_element_ns),
            ("getElementsByTagNameNS", 2, get_elements_by_tag_name_ns),
            ("importNode", 1, import_node),
            ("adoptNode", 1, adopt_node),
        ],
        &[],
    )?;
    define(
        ctx,
        "Node",
        &[
            ("getRootNode", 0, get_root_node),
            ("isEqualNode", 1, is_equal_node),
            ("isSameNode", 1, is_same_node),
            ("normalize", 0, normalize),
            ("hasChildNodes", 0, has_child_nodes),
        ],
        &[("baseURI", get_base_uri, None)],
    )?;
    for iface in ["HTMLElement", "SVGElement"] {
        define(
            ctx,
            iface,
            &[],
            &[("tabIndex", get_tab_index, Some(set_tab_index))],
        )?;
    }
    for iface in ["HTMLAnchorElement", "HTMLAreaElement"] {
        define(
            ctx,
            iface,
            &[],
            &[
                ("protocol", get_protocol, Some(set_protocol)),
                ("host", get_host, Some(set_host)),
                ("hostname", get_hostname, Some(set_hostname)),
                ("port", get_port, Some(set_port)),
                ("pathname", get_pathname, Some(set_pathname)),
                ("search", get_search, Some(set_search)),
                ("hash", get_hash, Some(set_hash)),
                ("username", get_username, Some(set_username)),
                ("password", get_password, Some(set_password)),
                ("origin", get_origin, None),
            ],
        )?;
    }
    define(
        ctx,
        "HTMLAnchorElement",
        &[],
        &[("text", get_text_content, Some(set_text_content))],
    )?;
    define(
        ctx,
        "HTMLOptionElement",
        &[],
        &[
            ("text", get_option_text, Some(set_text_content)),
            ("label", get_option_label, Some(set_option_label)),
            ("value", get_option_value, Some(set_option_value)),
            ("index", get_option_index, None),
            (
                "defaultSelected",
                get_default_selected,
                Some(set_default_selected),
            ),
        ],
    )?;
    define(
        ctx,
        "HTMLElement",
        &[("click", 0, click)],
        &[
            ("hidden", get_hidden, Some(set_hidden)),
            ("innerText", get_inner_text, Some(set_inner_text)),
            ("title", get_title, Some(set_title)),
            ("lang", get_lang, Some(set_lang)),
            ("dir", get_dir, Some(set_dir)),
            ("accessKey", get_access_key, Some(set_access_key)),
        ],
    )?;
    super::editing::install(ctx) // E101-M4
}

// --- helpers ---

fn need(args: &[JsValue], n: usize, what: &str) -> JsResult<()> {
    if args.len() < n {
        return Err(super::type_err(&format!(
            "Failed to execute '{what}': {n} argument(s) required"
        )));
    }
    Ok(())
}

/// A `DOMString?` namespace argument: `null` / `undefined` / `""` → `""`.
pub(crate) fn ns_arg(args: &[JsValue], i: usize, ctx: &mut Context) -> JsResult<String> {
    match args.get(i) {
        Some(v) if !v.is_null_or_undefined() => Ok(v.to_string(ctx)?.to_std_string_escaped()),
        _ => Ok(String::new()),
    }
}

fn with_state<R>(ctx: &Context, f: impl FnOnce(&DomState) -> R) -> Option<R> {
    let host = ctx.realm().host_defined();
    host.get::<DomState>().map(f)
}

pub(crate) fn str_val(s: &str) -> JsValue {
    JsString::from(s).into()
}

fn opt_str(s: Option<&str>) -> JsValue {
    s.map(str_val).unwrap_or_else(JsValue::null)
}

// --- CharacterData (offsets are UTF-16 code units) ---

fn char_data(h: &NodeHandle) -> Option<String> {
    match h.shared.borrow().kind(h.id) {
        NodeKind::Text(t) | NodeKind::Comment(t) | NodeKind::ProcessingInstruction(_, t) => Some(t.clone()),
        _ => None,
    }
}

/// Replace the data of a text / comment node and queue a mutation record.
pub(crate) fn write_data(ctx: &mut Context, h: &NodeHandle, data: &str) {
    h.shared.borrow_mut().set_character_data(h.id, data);
    super::observer::record_character_data(ctx, h.id);
}

fn units(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

fn units_arg(args: &[JsValue], i: usize, ctx: &mut Context) -> JsResult<Vec<u16>> {
    match args.get(i) {
        Some(v) => Ok(v.to_string(ctx)?.to_vec()),
        None => Ok(Vec::new()),
    }
}

/// `replaceData(offset, count, data)`, the primitive of the data methods.
fn replace(
    h: &NodeHandle,
    offset: u32,
    count: u32,
    data: &[u16],
    ctx: &mut Context,
) -> JsResult<()> {
    let mut cur = units(&char_data(h).unwrap_or_default());
    let offset = offset as usize;
    if offset > cur.len() {
        return Err(dom_err(
            ctx,
            "IndexSizeError",
            "The offset is greater than the length.",
        ));
    }
    let end = offset + (count as usize).min(cur.len() - offset);
    cur.splice(offset..end, data.iter().copied());
    write_data(ctx, h, &String::from_utf16_lossy(&cur));
    Ok(())
}

fn get_data(this: &JsValue, _a: &[JsValue], _ctx: &mut Context) -> JsResult<JsValue> {
    let h = NodeHandle::from_this(this)?;
    Ok(str_val(&char_data(&h).unwrap_or_default()))
}

fn set_data(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let h = NodeHandle::from_this(this)?;
    // `[LegacyNullToEmptyString]`
    let s = match args.first() {
        Some(v) if v.is_null() => String::new(),
        _ => arg_str(args, 0, ctx)?,
    };
    write_data(ctx, &h, &s);
    Ok(JsValue::undefined())
}

fn get_length(this: &JsValue, _a: &[JsValue], _ctx: &mut Context) -> JsResult<JsValue> {
    let h = NodeHandle::from_this(this)?;
    Ok(JsValue::from(
        units(&char_data(&h).unwrap_or_default()).len() as u32,
    ))
}

fn substring_data(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    need(args, 2, "substringData")?;
    let h = NodeHandle::from_this(this)?;
    let (offset, count) = (args[0].to_u32(ctx)? as usize, args[1].to_u32(ctx)? as usize);
    let cur = units(&char_data(&h).unwrap_or_default());
    if offset > cur.len() {
        return Err(dom_err(
            ctx,
            "IndexSizeError",
            "The offset is greater than the length.",
        ));
    }
    let end = offset + count.min(cur.len() - offset);
    Ok(JsString::from(&cur[offset..end]).into())
}

fn append_data(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    need(args, 1, "appendData")?;
    let h = NodeHandle::from_this(this)?;
    let data = units_arg(args, 0, ctx)?;
    let len = units(&char_data(&h).unwrap_or_default()).len() as u32;
    replace(&h, len, 0, &data, ctx)?;
    Ok(JsValue::undefined())
}

fn insert_data(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    need(args, 2, "insertData")?;
    let h = NodeHandle::from_this(this)?;
    let offset = args[0].to_u32(ctx)?;
    let data = units_arg(args, 1, ctx)?;
    replace(&h, offset, 0, &data, ctx)?;
    Ok(JsValue::undefined())
}

fn delete_data(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    need(args, 2, "deleteData")?;
    let h = NodeHandle::from_this(this)?;
    let (offset, count) = (args[0].to_u32(ctx)?, args[1].to_u32(ctx)?);
    replace(&h, offset, count, &[], ctx)?;
    Ok(JsValue::undefined())
}

fn replace_data(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    need(args, 3, "replaceData")?;
    let h = NodeHandle::from_this(this)?;
    let (offset, count) = (args[0].to_u32(ctx)?, args[1].to_u32(ctx)?);
    let data = units_arg(args, 2, ctx)?;
    replace(&h, offset, count, &data, ctx)?;
    Ok(JsValue::undefined())
}

/// `text.splitText(offset)`: the tail moves to a new Text node inserted after.
fn split_text(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    need(args, 1, "splitText")?;
    let h = NodeHandle::from_this(this)?;
    let offset = args[0].to_u32(ctx)? as usize;
    let cur = units(&char_data(&h).unwrap_or_default());
    if offset > cur.len() {
        return Err(dom_err(
            ctx,
            "IndexSizeError",
            "The offset is greater than the length.",
        ));
    }
    let tail = String::from_utf16_lossy(&cur[offset..]);
    let (new, parent) = {
        let mut doc = h.shared.borrow_mut();
        let new = doc.create_text(&tail);
        let parent = doc.parent(h.id);
        if let Some(p) = parent {
            let next = doc.next_sibling(h.id);
            let _ = doc.insert_before(p, new, next);
        }
        (new, parent)
    };
    if let Some(p) = parent {
        super::observer::record_childlist(ctx, p, vec![new], Vec::new());
    }
    write_data(ctx, &h, &String::from_utf16_lossy(&cur[..offset]));
    Ok(wrap_node(new, ctx)?.into())
}

/// The data of the contiguous Text siblings around this one, in order.
fn get_whole_text(this: &JsValue, _a: &[JsValue], _ctx: &mut Context) -> JsResult<JsValue> {
    let h = NodeHandle::from_this(this)?;
    let doc = h.shared.borrow();
    let is_text = |n: NodeId| matches!(doc.kind(n), NodeKind::Text(_));
    let mut first = h.id;
    while let Some(p) = doc.prev_sibling(first).filter(|&p| is_text(p)) {
        first = p;
    }
    let mut out = String::new();
    let mut cur = Some(first);
    while let Some(n) = cur.filter(|&n| is_text(n)) {
        if let NodeKind::Text(t) = doc.kind(n) {
            out.push_str(t);
        }
        cur = doc.next_sibling(n);
    }
    Ok(str_val(&out))
}

// --- DocumentType ---

fn doctype_field(this: &JsValue, f: fn(&starfish_dom::Doctype) -> &str) -> JsResult<JsValue> {
    let h = NodeHandle::from_this(this)?;
    let doc = h.shared.borrow();
    Ok(match doc.kind(h.id) {
        NodeKind::Doctype(d) => str_val(f(d)),
        _ => JsValue::undefined(),
    })
}

fn get_doctype_name(this: &JsValue, _a: &[JsValue], _ctx: &mut Context) -> JsResult<JsValue> {
    doctype_field(this, |d| &d.name)
}

fn get_doctype_public(this: &JsValue, _a: &[JsValue], _ctx: &mut Context) -> JsResult<JsValue> {
    doctype_field(this, |d| &d.public_id)
}

fn get_doctype_system(this: &JsValue, _a: &[JsValue], _ctx: &mut Context) -> JsResult<JsValue> {
    doctype_field(this, |d| &d.system_id)
}

// --- Element namespaces ---

/// `(namespace, prefix, localName)` of element `id`.
pub(crate) fn element_names(ctx: &Context, h: &NodeHandle) -> (String, Option<String>, String) {
    let doc = h.shared.borrow();
    let name = doc.tag_name(h.id).unwrap_or_default().to_string();
    with_state(ctx, |state| {
        // E157-M3: what scripts said is known by node id, of this realm's document alone.
        // shortcut: of another's, what its document says; ask its realm when that matters.
        if !std::rc::Rc::ptr_eq(&state.doc, &h.shared) {
            let (p, l) = split_qname(&name, doc.has_own_namespace(h.id));
            return (doc.namespace(h.id).to_string(), p.map(str::to_string), l.to_string());
        }
        let ns = element_ns(state, &doc, h.id);
        let namespaced = state.element_ns.borrow().contains_key(&h.id.index()) || doc.has_own_namespace(h.id);
        let (p, l) = split_qname(&name, namespaced);
        (ns, p.map(str::to_string), l.to_string())
    })
    .unwrap_or((XHTML_NS.to_string(), None, name.clone()))
}

fn get_namespace_uri(this: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let h = NodeHandle::from_this(this)?;
    let (ns, _, _) = element_names(ctx, &h);
    Ok(if ns.is_empty() {
        JsValue::null()
    } else {
        str_val(&ns)
    })
}

fn get_prefix(this: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let h = NodeHandle::from_this(this)?;
    let (_, p, _) = element_names(ctx, &h);
    Ok(opt_str(p.as_deref()))
}

fn get_local_name(this: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let h = NodeHandle::from_this(this)?;
    let (_, _, l) = element_names(ctx, &h);
    Ok(str_val(&l))
}

/// The namespace of the attribute `name` of `id` (`""` = null).
pub(crate) fn attr_namespace(state: &DomState, doc: &Document, id: NodeId, name: &str) -> String {
    let said = state.attr_ns.borrow();
    if let Some(ns) = (!said.is_empty()).then(|| said.get(&(id.index(), name.into()))).flatten() {
        return ns.clone();
    }
    let prefix = match name.split_once(':') {
        Some((p, _)) => p,
        None if name == "xmlns" => name,
        None => return String::new(),
    };
    // E157-M3: as the parsers give them.
    let xml = super::interfaces::xml_type(state, doc, id).is_some();
    if !xml && element_ns(state, doc, id) == XHTML_NS {
        return String::new();
    }
    match prefix {
        "xml" => XML_NS.into(),
        "xmlns" => XMLNS_NS.into(),
        "xlink" if !xml => "http://www.w3.org/1999/xlink".into(),
        _ if xml => {
            let up = std::iter::successors(Some(id), |&n| doc.parent(n));
            let said = up.filter_map(|n| doc.get_attribute(n, &format!("xmlns:{prefix}"))).next();
            said.unwrap_or_default().into()
        }
        _ => String::new(),
    }
}

/// E157-M3: `setAttribute(name)` made an attribute that is in no namespace, whatever its
/// name looks like.
pub(crate) fn note_attr_without_ns(ctx: &Context, id: NodeId, name: &str) {
    if name.contains(':') || name == "xmlns" {
        with_state(ctx, |s| s.attr_ns.borrow_mut().insert((id.index(), name.into()), String::new()));
    }
}

/// The attribute names of `id` with their namespace (`""` = null).
pub(crate) fn attrs_with_ns(ctx: &Context, h: &NodeHandle) -> Vec<(String, String, String)> {
    let doc = h.shared.borrow();
    let names = doc.attribute_names(h.id);
    with_state(ctx, |state| {
        names
            .iter()
            .map(|n| {
                let own = std::rc::Rc::ptr_eq(&state.doc, &h.shared);
                let ns = if own { attr_namespace(state, &doc, h.id, n) } else { String::new() };
                let v = doc.get_attribute(h.id, n).unwrap_or_default().to_string();
                (n.clone(), ns, v)
            })
            .collect()
    })
    .unwrap_or_default()
}

/// The qualified name of the attribute `(ns, local)` on `h`, if present.
fn find_attr_ns(ctx: &Context, h: &NodeHandle, ns: &str, local: &str) -> Option<String> {
    attrs_with_ns(ctx, h)
        .into_iter()
        .find(|(n, a_ns, _)| a_ns == ns && split_qname(n, !a_ns.is_empty()).1 == local)
        .map(|(n, _, _)| n)
}

fn get_attribute_ns(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let h = NodeHandle::from_this(this)?;
    let ns = ns_arg(args, 0, ctx)?;
    let local = arg_str(args, 1, ctx)?;
    let name = find_attr_ns(ctx, &h, &ns, &local);
    let doc = h.shared.borrow();
    Ok(opt_str(name.and_then(|n| doc.get_attribute(h.id, &n))))
}

fn has_attribute_ns(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let h = NodeHandle::from_this(this)?;
    let ns = ns_arg(args, 0, ctx)?;
    let local = arg_str(args, 1, ctx)?;
    Ok(find_attr_ns(ctx, &h, &ns, &local).is_some().into())
}

fn has_attributes(this: &JsValue, _a: &[JsValue], _ctx: &mut Context) -> JsResult<JsValue> {
    let h = NodeHandle::from_this(this)?;
    let any = !h.shared.borrow().attribute_names(h.id).is_empty();
    Ok(any.into())
}

/// XML `Name` production (approximate: Unicode letters / digits for the
/// non-ASCII ranges).
pub(crate) fn is_xml_name(s: &str) -> bool {
    let mut chars = s.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    let start = |c: char| {
        c == ':' || c == '_' || c.is_ascii_alphabetic() || (c as u32 >= 0xC0 && c.is_alphanumeric())
    };
    start(first)
        && chars.all(|c| {
            start(c)
                || c.is_ascii_digit()
                || c == '-'
                || c == '.'
                || c == '\u{B7}'
                || (c as u32 >= 0x300 && !c.is_whitespace())
        })
}

/// E157-M3: DOM "valid attribute local name".
pub(crate) fn is_attribute_name(s: &str) -> bool {
    !s.is_empty() && !s.contains([' ', '\t', '\n', '\r', '\x0c', '\0', '/', '=', '>'])
}

/// E157-M3: DOM "valid element local name".
pub(crate) fn is_element_name(s: &str) -> bool {
    match s.chars().next() {
        Some(c) if c.is_ascii_alphabetic() => !s.contains([' ', '\t', '\n', '\r', '\x0c', '\0', '/', '>']),
        Some(c) if matches!(c, ':' | '_') || !c.is_ascii() => {
            s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '.' | ':' | '_') || !c.is_ascii())
        }
        _ => false,
    }
}

/// DOM "validate and extract": `(prefix, localName)` or the exception name. `valid`:
/// what the local name has to be.
pub(crate) fn validate_and_extract<'a>(
    ns: &str,
    qname: &'a str,
    valid: fn(&str) -> bool,
) -> Result<(Option<&'a str>, &'a str), &'static str> {
    let (prefix, local) = split_qname(qname, true);
    let prefix_ok = |p: &str| !p.is_empty() && !p.contains([' ', '\t', '\n', '\r', '\x0c', '\0', '/', '>']);
    if !prefix.is_none_or(prefix_ok) || !valid(local) {
        return Err("InvalidCharacterError");
    }
    if prefix.is_some() && ns.is_empty()
        || prefix == Some("xml") && ns != XML_NS
        || (qname == "xmlns" || prefix == Some("xmlns")) != (ns == XMLNS_NS)
    {
        return Err("NamespaceError");
    }
    Ok((prefix, local))
}

fn set_attribute_ns(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    need(args, 3, "setAttributeNS")?;
    let h = NodeHandle::from_this(this)?;
    let ns = ns_arg(args, 0, ctx)?;
    let qname = arg_str(args, 1, ctx)?;
    let value = arg_str(args, 2, ctx)?;
    validate_and_extract(&ns, &qname, is_attribute_name).map_err(|e| dom_err(ctx, e, "Invalid qualified name."))?;
    put_attribute(ctx, &h, ns, qname, value);
    Ok(JsValue::undefined())
}

/// DOM "set an attribute value", names checked already.
fn put_attribute(ctx: &mut Context, h: &NodeHandle, ns: String, qname: String, value: String) {
    let local = split_qname(&qname, !ns.is_empty()).1;
    let name = find_attr_ns(ctx, h, &ns, local).unwrap_or_else(|| qname.clone());
    let old = h
        .shared
        .borrow()
        .get_attribute(h.id, &name)
        .map(str::to_owned);
    h.shared.borrow_mut().set_attribute_raw(h.id, &name, &value);
    if !ns.is_empty() {
        with_state(ctx, |s| {
            s.attr_ns
                .borrow_mut()
                .insert((h.id.index(), name.clone()), ns)
        });
    }
    super::observer::record_attribute(ctx, h.id, &name);
    super::custom_elements::react_attribute_changed(ctx, h.id, &name, old, Some(value));
}

/// E144-M9: a hidden property of an `Attr`.
fn slot(o: &JsObject, name: &str, value: JsValue, ctx: &mut Context) -> JsResult<()> {
    let d = PropertyDescriptor::builder().value(value).writable(true).configurable(true);
    o.define_property_or_throw(JsString::from(name), d, ctx).map(drop)
}

fn new_attr(name: JsValue, ns: JsValue, value: JsValue, ctx: &mut Context) -> JsResult<JsObject> {
    let attr = JsObject::with_object_proto(ctx.intrinsics());
    attr.set_prototype(proto(ctx, "Attr"));
    slot(&attr, "__sf_name", name, ctx)?;
    slot(&attr, "__sf_ns", ns, ctx)?;
    slot(&attr, "__sf_value", value, ctx)?;
    slot(&attr, "__sf_owner", JsValue::null(), ctx)?;
    Ok(attr)
}

/// E144-M9: `node(qualified name, namespace or null, value)`: a new `Attr`.
fn attribute_node(_t: &JsValue, a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let arg = |i| a.get(i).cloned().unwrap_or_default();
    Ok(new_attr(arg(0), arg(1), arg(2), ctx)?.into())
}

/// E144-M9: `nodes(el, map, old)`: the `Attr`s of the attributes `el` has now: those
/// of `old` that are still there, and new ones. A `map` gets them as its
/// properties, by index and by name.
fn attribute_nodes(_t: &JsValue, a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let h = super::node::arg_node(a, 0)?;
    let map = a.get(1).and_then(JsValue::as_object);
    // (local name, namespace, qualified name, `Attr`)
    let mut old = Vec::new();
    if let Some(list) = a.get(2).and_then(JsValue::as_object) {
        for i in 0..list.get(js_string!("length"), ctx)?.to_length(ctx)? {
            let Some(attr) = list.get(i, ctx)?.as_object() else { continue };
            let name = attr.get(js_string!("__sf_name"), ctx)?.to_string(ctx)?;
            let ns = match attr.get(js_string!("__sf_ns"), ctx)? {
                v if v.is_null() => String::new(),
                v => v.to_string(ctx)?.to_std_string_escaped(),
            };
            old.push((name.to_std_string_escaped(), ns, attr));
        }
    }
    let html = with_state(ctx, |s| element_ns(s, &h.shared.borrow(), h.id) == XHTML_NS);
    let put = |map: &JsObject, key: PropertyKey, attr: &JsObject, enumerable, ctx: &mut Context| {
        let d = PropertyDescriptor::builder().value(attr.clone()).writable(false);
        map.define_property_or_throw(key, d.enumerable(enumerable).configurable(true), ctx)
    };
    let mut out = Vec::new();
    let mut same = true; // so far each is where it was
    for (i, (name, ns, value)) in attrs_with_ns(ctx, &h).into_iter().enumerate() {
        let local = split_qname(&name, !ns.is_empty()).1;
        let is = |o: &(String, String, JsObject)| {
            o.1 == ns && split_qname(&o.0, !o.1.is_empty()).1 == local
        };
        let at = old.iter().position(is);
        let attr = match at {
            Some(at) => {
                let attr = old[at].2.clone();
                attr.set(js_string!("__sf_value"), str_val(&value), true, ctx)?;
                attr
            }
            None => {
                let ns = opt_str(Some(ns.as_str()).filter(|ns| !ns.is_empty()));
                let attr = new_attr(str_val(&name), ns, str_val(&value), ctx)?;
                slot(&attr, "__sf_owner", a[0].clone(), ctx)?;
                attr
            }
        };
        if let Some(map) = &map {
            if same && at != Some(i) {
                same = false;
                for (j, (name, _, attr)) in old.iter().enumerate().skip(i) {
                    forget(map, j, name, attr, ctx)?;
                }
            }
            let has = if at == Some(i) { map.has_own_property(i as u32, ctx)? } else { false };
            if !has {
                put(map, (i as u32).into(), &attr, true, ctx)?;
                let key = JsString::from(name.as_str());
                let upper = name.bytes().any(|b| b.is_ascii_uppercase());
                let shown = html != Some(true) || !upper;
                if shown && !map.has_property(key.clone(), ctx)? {
                    put(map, key.into(), &attr, false, ctx)?;
                }
            }
        }
        out.push(attr.into());
    }
    if let Some(map) = map.filter(|_| same) {
        for (j, (name, _, attr)) in old.iter().enumerate().skip(out.len()) {
            forget(&map, j, name, attr, ctx)?;
        }
    }
    Ok(JsArray::from_iter(out, ctx).into())
}

/// Take the properties of `attr`, the `i`th attribute until now, from `map`.
fn forget(
    map: &JsObject,
    i: usize,
    name: &str,
    attr: &JsObject,
    ctx: &mut Context,
) -> JsResult<()> {
    map.delete_property_or_throw(i as u32, ctx)?;
    let key = JsString::from(name);
    let own = map.has_own_property(key.clone(), ctx)?;
    if own && map.get(key.clone(), ctx)?.as_object().as_ref() == Some(attr) {
        map.delete_property_or_throw(key, ctx)?;
    }
    Ok(())
}

/// E144-M3: `attributes(el)` for `custom_elements.js`: its attributes as
/// [qualified name, namespace or null, value, …].
pub(crate) fn attribute_list(_t: &JsValue, a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let h = super::node::arg_node(a, 0)?;
    let mut out = Vec::new();
    for (name, ns, value) in attrs_with_ns(ctx, &h) {
        let ns = opt_str(Some(ns.as_str()).filter(|ns| !ns.is_empty()));
        out.extend([str_val(&name), ns, str_val(&value)]);
    }
    Ok(JsArray::from_iter(out, ctx).into())
}

/// E144-M9: `watch(el)`: there is a `NamedNodeMap` of `el` now.
fn watch_attributes(_t: &JsValue, a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let h = super::node::arg_node(a, 0)?;
    with_state(ctx, |s| s.attr_maps.borrow_mut().0.insert(h.id.index()));
    Ok(JsValue::undefined())
}

/// E144-M9: an attribute of `id` changed: its `NamedNodeMap`, if any, follows.
pub(crate) fn refresh_attributes(ctx: &mut Context, id: NodeId) {
    let hook = with_state(ctx, |s| {
        let maps = s.attr_maps.borrow();
        maps.0.contains(&id.index()).then(|| maps.1.clone()).flatten()
    });
    if let (Some(hook), Ok(el)) = (hook.flatten(), wrap_node(id, ctx)) {
        let _ = hook.call(&JsValue::undefined(), &[el.into()], ctx);
    }
}

/// E144-M9: `data(el, name)`: the attribute behind `el.dataset[name]`, or
/// `undefined`.
fn data_get(_t: &JsValue, args: &[JsValue], _ctx: &mut Context) -> JsResult<JsValue> {
    let h = super::node::arg_node(args, 0)?;
    let Some(name) = args.get(1).and_then(JsValue::as_string) else {
        return Ok(JsValue::undefined());
    };
    let mut attr = String::from("data-");
    let mut hyphen = false;
    for c in name.to_std_string_escaped().chars() {
        if hyphen && c.is_ascii_lowercase() {
            return Ok(JsValue::undefined()); // the name of `data-a-b` is `aB`
        }
        hyphen = c == '-';
        if c.is_ascii_uppercase() {
            attr.push('-');
        }
        attr.push(c.to_ascii_lowercase());
    }
    let doc = h.shared.borrow();
    Ok(doc.get_attribute(h.id, &attr).map_or(JsValue::undefined(), str_val))
}

/// E144-M9: `dataNames(el)`: the names `el.dataset` has.
fn data_names(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let h = super::node::arg_node(args, 0)?;
    let mut names: Vec<JsValue> = Vec::new();
    for attr in h.shared.borrow().attribute_names(h.id) {
        let Some(rest) = attr.strip_prefix("data-") else { continue };
        if rest.bytes().any(|b| b.is_ascii_uppercase()) {
            continue;
        }
        let (mut name, mut chars) = (String::new(), rest.chars().peekable());
        while let Some(c) = chars.next() {
            match chars.next_if(|n| c == '-' && n.is_ascii_lowercase()) {
                Some(n) => name.push(n.to_ascii_uppercase()),
                None => name.push(c),
            }
        }
        names.push(str_val(&name));
    }
    Ok(JsArray::from_iter(names, ctx).into())
}

/// `set(el, qualified name, namespace, value)`.
fn attribute_set(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let h = super::node::arg_node(args, 0)?;
    let (name, ns) = (arg_str(args, 1, ctx)?, ns_arg(args, 2, ctx)?);
    let value = arg_str(args, 3, ctx)?;
    let added = h.shared.borrow().get_attribute(h.id, &name).is_none();
    put_attribute(ctx, &h, ns, name.clone(), value);
    if added {
        super::handler::attribute_added(&h, &name, ctx);
    }
    Ok(JsValue::undefined())
}

/// `remove(el, namespace, local name)`.
fn attribute_remove(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    remove_attribute_ns(&args.first().cloned().unwrap_or_default(), &args[1..], ctx)
}

/// `check(namespace, name, one)`: throw unless `name` is a valid qualified
/// name (a valid name when `one`).
fn attribute_check(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let (ns, name) = (ns_arg(args, 0, ctx)?, arg_str(args, 1, ctx)?);
    let checked = if args.get(2).is_some_and(JsValue::to_boolean) {
        is_attribute_name(&name).then_some(()).ok_or("InvalidCharacterError")
    } else {
        validate_and_extract(&ns, &name, is_attribute_name).map(drop)
    };
    checked.map_err(|e| dom_err(ctx, e, "Invalid attribute name."))?;
    Ok(JsValue::undefined())
}

/// Evaluate `attrs.js`.
pub(crate) fn install_attrs(ctx: &mut Context, document: &JsObject) -> JsResult<()> {
    let shim = ctx.eval(Source::from_bytes(include_str!("attrs.js")))?;
    let shim = shim.as_callable().ok_or_else(|| super::type_err("not a function"))?;
    let natives: [(&str, NativeFn); 9] = [
        ("version", super::html::version),
        ("nodes", attribute_nodes),
        ("node", attribute_node),
        ("watch", watch_attributes),
        ("data", data_get),
        ("dataNames", data_names),
        ("set", attribute_set),
        ("remove", attribute_remove),
        ("check", attribute_check),
    ];
    let mut native = ObjectInitializer::new(ctx);
    for (name, f) in natives {
        native.function(super::on_arg(f), JsString::from(name), 1);
    }
    let native = native.build();
    let hook = shim.call(&JsValue::undefined(), &[document.clone().into(), native.into()], ctx)?;
    with_state(ctx, |s| s.attr_maps.borrow_mut().1 = hook.as_object());
    Ok(())
}

fn remove_attribute_ns(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let h = NodeHandle::from_this(this)?;
    let ns = ns_arg(args, 0, ctx)?;
    let local = arg_str(args, 1, ctx)?;
    if let Some(name) = find_attr_ns(ctx, &h, &ns, &local) {
        let old = h
            .shared
            .borrow()
            .get_attribute(h.id, &name)
            .map(str::to_owned);
        h.shared.borrow_mut().remove_attribute_raw(h.id, &name);
        super::observer::record_attribute(ctx, h.id, &name);
        with_state(ctx, |s| {
            s.attr_ns.borrow_mut().remove(&(h.id.index(), name.clone()))
        });
        super::custom_elements::react_attribute_ns(ctx, h.id, &name, &ns, old, None);
    }
    Ok(JsValue::undefined())
}

/// Descendant elements (document order) matching `(namespace, localName)`;
/// `"*"` matches any.
fn get_elements_by_tag_name_ns(
    this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> JsResult<JsValue> {
    let h = NodeHandle::from_this(this)?;
    let ns = ns_arg(args, 0, ctx)?;
    let local = arg_str(args, 1, ctx)?;
    let ids: Vec<NodeId> = {
        let doc = h.shared.borrow();
        let mut out = Vec::new();
        let mut stack: Vec<NodeId> = doc.children(h.id).into_iter().rev().collect();
        while let Some(n) = stack.pop() {
            if doc.tag_name(n).is_some() {
                let (e_ns, _, e_local) = element_names(
                    ctx,
                    &NodeHandle {
                        shared: h.shared.clone(),
                        id: n,
                    },
                );
                if (ns == "*" || ns == e_ns) && (local == "*" || local == e_local) {
                    out.push(n);
                }
            }
            stack.extend(doc.children(n).into_iter().rev());
        }
        out
    };
    nodes_to_array(&ids, ctx)
}

// --- Document ---

fn create_comment(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let h = NodeHandle::from_this(this)?;
    let data = arg_str(args, 0, ctx)?;
    let id = h.shared.borrow_mut().create_comment(&data);
    Ok(wrap_node(id, ctx)?.into())
}

/// E110-M1: `createProcessingInstruction(target, data)`: the target must be
/// a name and the data must not close it (`?>`).
fn create_processing_instruction(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    need(args, 2, "createProcessingInstruction")?;
    let h = NodeHandle::from_this(this)?;
    let (target, data) = (arg_str(args, 0, ctx)?, arg_str(args, 1, ctx)?);
    if !is_xml_name(&target) || data.contains("?>") {
        return Err(super::interfaces::dom_err(ctx, "InvalidCharacterError", "Not a valid processing instruction."));
    }
    let id = h.shared.borrow_mut().create_processing_instruction(&target, &data);
    Ok(wrap_node(id, ctx)?.into())
}

fn get_pi_target(this: &JsValue, _a: &[JsValue], _c: &mut Context) -> JsResult<JsValue> {
    let h = NodeHandle::from_this(this)?;
    let doc = h.shared.borrow();
    let v = match doc.kind(h.id) {
        NodeKind::ProcessingInstruction(t, _) => JsString::from(t.as_str()).into(),
        _ => JsValue::undefined(),
    };
    Ok(v)
}

/// Record the namespace of a script-created element.
pub(crate) fn note_element_ns(ctx: &Context, id: NodeId, ns: &str) {
    with_state(ctx, |s| {
        s.element_ns.borrow_mut().insert(id.index(), ns.to_string())
    });
}

fn create_element_ns(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    need(args, 2, "createElementNS")?;
    let h = NodeHandle::from_this(this)?;
    let ns = ns_arg(args, 0, ctx)?;
    let qname = arg_str(args, 1, ctx)?;
    validate_and_extract(&ns, &qname, is_element_name).map_err(|e| dom_err(ctx, e, "Invalid qualified name."))?;
    // E144-M2: a defined custom element runs its constructor.
    let is = super::document::is_option(args.get(2), ctx)?;
    if ns == XHTML_NS && h.id == h.shared.borrow().root() {
        let local = split_qname(&qname, true).1;
        if let Some(el) = super::custom_elements::create_defined(local, &is, ctx) {
            return Ok(el.into());
        }
    }
    let id = h.shared.borrow_mut().create_element_ns(&qname);
    h.shared.borrow_mut().set_namespace(id, &ns); // E136-M3
    note_element_ns(ctx, id, &ns);
    super::script::created(ctx, &h.shared.borrow(), id);
    super::custom_elements::set_is(ctx, id, &is);
    Ok(wrap_node(id, ctx)?.into())
}

/// `importNode(node, deep)`: a clone (one arena serves every document but
/// those of frames, whose nodes are copied over).
fn import_node(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let h = NodeHandle::from_this(this)?;
    let node = super::node::arg_node(args, 0)?;
    if matches!(
        node.shared.borrow().kind(node.id),
        NodeKind::Document | NodeKind::ShadowRoot(_)
    ) {
        return Err(dom_err(
            ctx,
            "NotSupportedError",
            "Cannot import a document or shadow root.",
        ));
    }
    let deep = args.get(1).is_some_and(JsValue::to_boolean);
    if !std::rc::Rc::ptr_eq(&h.shared, &node.shared) {
        let mut doc = h.shared.borrow_mut();
        let id = doc.import_subtree(&node.shared.borrow(), node.id);
        for child in doc.children(id) {
            if !deep {
                doc.detach(child);
            }
        }
        drop(doc);
        super::script::cloned(ctx, &node.shared, node.id, id); // E154-M1
        super::custom_elements::react_cloned(ctx, id, None); // E144-M2
        return Ok(wrap_node(id, ctx)?.into());
    }
    let id = {
        let mut doc = h.shared.borrow_mut();
        if deep {
            doc.clone_node_deep(node.id)
        } else {
            doc.clone_node_shallow(node.id)
        }
    };
    copy_ns(ctx, node.id, id);
    super::script::cloned(ctx, &node.shared, node.id, id); // E154-M1
    super::custom_elements::react_cloned(ctx, id, None); // E144-M2
    Ok(wrap_node(id, ctx)?.into())
}

/// Carry a cloned element's recorded namespace to its clone (root only).
pub(crate) fn copy_ns(ctx: &Context, from: NodeId, to: NodeId) {
    with_state(ctx, |s| {
        let ns = s.element_ns.borrow().get(&from.index()).cloned();
        if let Some(ns) = ns {
            s.element_ns.borrow_mut().insert(to.index(), ns);
        }
    });
}

/// `adoptNode(node)`: detach it (one arena serves every document but those
/// of frames, whose nodes move over).
fn adopt_node(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let _ = NodeHandle::from_this(this)?;
    let document = this.as_object();
    let root = super::node::arg_node(args, 0)?;
    if !matches!(root.shared.borrow().kind(root.id), NodeKind::Document) {
        crate::frames::adopt(ctx, args.first())?;
    }
    let node = super::node::arg_node(args, 0)?;
    if matches!(node.shared.borrow().kind(node.id), NodeKind::Document) {
        return Err(dom_err(
            ctx,
            "NotSupportedError",
            "Cannot adopt a document.",
        ));
    }
    let parent = {
        let mut doc = node.shared.borrow_mut();
        let p = doc.parent(node.id);
        if !matches!(doc.kind(node.id), NodeKind::ShadowRoot(_)) {
            doc.detach(node.id);
        }
        p
    };
    if let Some(p) = parent {
        super::observer::record_childlist(ctx, p, Vec::new(), vec![node.id]);
    }
    if let Some(document) = document {
        super::custom_elements::react_adopted(ctx, node.id, &document); // E144-M2
    }
    Ok(args[0].clone())
}

// --- Node ---

/// `getRootNode({ composed })`: the tree root, past shadow roots if composed.
fn get_root_node(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let h = NodeHandle::from_this(this)?;
    let composed = match args.first().and_then(JsValue::as_object) {
        Some(o) => o.get(js_string!("composed"), ctx)?.to_boolean(),
        None => false,
    };
    let root = {
        let doc = h.shared.borrow();
        let mut cur = h.id;
        loop {
            let shadow = matches!(doc.kind(cur), NodeKind::ShadowRoot(_));
            match doc.parent(cur) {
                Some(p) if !shadow || composed => cur = p,
                _ => break cur,
            }
        }
    };
    Ok(wrap_node(root, ctx)?.into())
}

fn is_same_node(this: &JsValue, args: &[JsValue], _ctx: &mut Context) -> JsResult<JsValue> {
    let same = match (this.as_object(), args.first().and_then(JsValue::as_object)) {
        (Some(a), Some(b)) => a == b,
        _ => false,
    };
    Ok(same.into())
}

fn is_equal_node(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let a = NodeHandle::from_this(this)?;
    let Some(b) = args
        .first()
        .and_then(JsValue::as_object)
        .and_then(|o| o.downcast_ref::<NodeHandle>().map(|h| h.clone()))
    else {
        return Ok(false.into());
    };
    Ok(equal(ctx, &a, &b).into())
}

// E146-M1: `b` may be of another frame's document.
fn equal(ctx: &Context, a: &NodeHandle, b: &NodeHandle) -> bool {
    let kind = |h: &NodeHandle| h.shared.borrow().kind(h.id).clone();
    let (ka, kb) = (kind(a), kind(b));
    let same = match (&ka, &kb) {
        (NodeKind::Element(_), NodeKind::Element(_)) => {
            let mut x = attrs_with_ns(ctx, a);
            let mut y = attrs_with_ns(ctx, b);
            x.sort();
            y.sort();
            element_names(ctx, a) == element_names(ctx, b) && x == y
        }
        (NodeKind::Text(x), NodeKind::Text(y)) | (NodeKind::Comment(x), NodeKind::Comment(y)) => {
            x == y
        }
        (NodeKind::ProcessingInstruction(t, x), NodeKind::ProcessingInstruction(u, y)) => t == u && x == y,
        (NodeKind::Doctype(x), NodeKind::Doctype(y)) => {
            x.name == y.name && x.public_id == y.public_id && x.system_id == y.system_id
        }
        (NodeKind::Document, NodeKind::Document)
        | (NodeKind::DocumentFragment, NodeKind::DocumentFragment)
        | (NodeKind::ShadowRoot(_), NodeKind::ShadowRoot(_)) => true,
        _ => false,
    };
    if !same {
        return false;
    }
    let children = |h: &NodeHandle| h.shared.borrow().children(h.id);
    let at = |h: &NodeHandle, id| NodeHandle { shared: h.shared.clone(), id };
    let (ca, cb) = (children(a), children(b));
    ca.len() == cb.len()
        && ca.iter().zip(&cb).all(|(&x, &y)| equal(ctx, &at(a, x), &at(b, y)))
}

/// `normalize()`: drop empty Text nodes, merge runs of adjacent Text nodes.
fn normalize(this: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let h = NodeHandle::from_this(this)?;
    let mut stack = vec![h.id];
    while let Some(n) = stack.pop() {
        let kids = h.shared.borrow().children(n);
        let mut i = 0;
        while i < kids.len() {
            let k = kids[i];
            let text = match h.shared.borrow().kind(k) {
                NodeKind::Text(t) => Some(t.clone()),
                _ => None,
            };
            let Some(mut data) = text else {
                stack.push(k);
                i += 1;
                continue;
            };
            // E123-M3: an empty one goes alone; it takes no following text.
            if data.is_empty() {
                h.shared.borrow_mut().detach(k);
                super::observer::record_childlist(ctx, n, Vec::new(), vec![k]);
                i += 1;
                continue;
            }
            let mut removed = Vec::new();
            let mut j = i + 1;
            while j < kids.len() {
                let next = match h.shared.borrow().kind(kids[j]) {
                    NodeKind::Text(t) => Some(t.clone()),
                    _ => None,
                };
                let Some(t) = next else { break };
                data.push_str(&t);
                removed.push(kids[j]);
                j += 1;
            }
            if !removed.is_empty() {
                write_data(
                    ctx,
                    &NodeHandle {
                        shared: h.shared.clone(),
                        id: k,
                    },
                    &data,
                );
            }
            if !removed.is_empty() {
                {
                    let mut doc = h.shared.borrow_mut();
                    for &r in &removed {
                        doc.detach(r);
                    }
                }
                super::observer::record_childlist(ctx, n, Vec::new(), removed);
            }
            i = j;
        }
    }
    Ok(JsValue::undefined())
}

fn has_child_nodes(this: &JsValue, _a: &[JsValue], _ctx: &mut Context) -> JsResult<JsValue> {
    let h = NodeHandle::from_this(this)?;
    let any = h.shared.borrow().first_child(h.id).is_some();
    Ok(any.into())
}

fn get_base_uri(_this: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let base = with_state(ctx, |s| s.document_base().to_string()).unwrap_or_default();
    Ok(str_val(&base))
}

// --- HTMLElement ---

pub(crate) fn attr_get(this: &JsValue, name: &str) -> JsResult<Option<String>> {
    let h = NodeHandle::from_this(this)?;
    let v = h
        .shared
        .borrow()
        .get_attribute(h.id, name)
        .map(str::to_string);
    Ok(v)
}

pub(crate) fn attr_set(
    this: &JsValue,
    name: &str,
    value: Option<&str>,
    ctx: &mut Context,
) -> JsResult<JsValue> {
    let h = NodeHandle::from_this(this)?;
    let old = h
        .shared
        .borrow()
        .get_attribute(h.id, name)
        .map(str::to_owned);
    match value {
        Some(v) => h.shared.borrow_mut().set_attribute(h.id, name, v),
        None => {
            h.shared.borrow_mut().remove_attribute(h.id, name);
        }
    }
    super::observer::record_attribute(ctx, h.id, name);
    super::custom_elements::react_attribute_changed(
        ctx,
        h.id,
        name,
        old,
        value.map(str::to_string),
    );
    Ok(JsValue::undefined())
}

fn reflect_get(this: &JsValue, name: &str) -> JsResult<JsValue> {
    Ok(str_val(&attr_get(this, name)?.unwrap_or_default()))
}

fn reflect_set(
    this: &JsValue,
    name: &str,
    args: &[JsValue],
    ctx: &mut Context,
) -> JsResult<JsValue> {
    let v = arg_str(args, 0, ctx)?;
    attr_set(this, name, Some(&v), ctx)
}

fn get_title(this: &JsValue, _a: &[JsValue], _ctx: &mut Context) -> JsResult<JsValue> {
    reflect_get(this, "title")
}
fn set_title(this: &JsValue, a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    reflect_set(this, "title", a, ctx)
}
fn get_lang(this: &JsValue, _a: &[JsValue], _ctx: &mut Context) -> JsResult<JsValue> {
    reflect_get(this, "lang")
}
fn set_lang(this: &JsValue, a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    reflect_set(this, "lang", a, ctx)
}
fn get_access_key(this: &JsValue, _a: &[JsValue], _ctx: &mut Context) -> JsResult<JsValue> {
    reflect_get(this, "accesskey")
}
fn set_access_key(this: &JsValue, a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    reflect_set(this, "accesskey", a, ctx)
}

/// `dir` is an enumerated attribute: `ltr` / `rtl` / `auto` (lowercased), else "".
fn get_dir(this: &JsValue, _a: &[JsValue], _ctx: &mut Context) -> JsResult<JsValue> {
    let v = attr_get(this, "dir")?
        .unwrap_or_default()
        .to_ascii_lowercase();
    Ok(str_val(if matches!(v.as_str(), "ltr" | "rtl" | "auto") {
        &v
    } else {
        ""
    }))
}
fn set_dir(this: &JsValue, a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    reflect_set(this, "dir", a, ctx)
}

fn get_hidden(this: &JsValue, _a: &[JsValue], _ctx: &mut Context) -> JsResult<JsValue> {
    Ok(attr_get(this, "hidden")?.is_some().into())
}

fn set_hidden(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let on = args.first().is_some_and(JsValue::to_boolean);
    attr_set(this, "hidden", on.then_some(""), ctx)
}

/// HTML "rules for parsing integers".
pub(crate) fn parse_html_int(s: &str) -> Option<i64> {
    let s = s.trim_start_matches([' ', '\t', '\n', '\x0c', '\r']);
    let (neg, digits) = match s.as_bytes().first() {
        Some(b'-') => (true, &s[1..]),
        Some(b'+') => (false, &s[1..]),
        _ => (false, s),
    };
    let end = digits.bytes().take_while(u8::is_ascii_digit).count();
    let n: i64 = digits[..end].parse().ok()?;
    Some(if neg { -n } else { n })
}

/// `tabIndex`: the parsed `tabindex` attribute, else 0 for elements that are
/// focusable by default (links, form controls, iframe, object, the first
/// `<summary>` of a `<details>`), else -1.
fn get_tab_index(this: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let h = NodeHandle::from_this(this)?;
    if let Some(n) = attr_get(this, "tabindex")?
        .as_deref()
        .and_then(parse_html_int)
    {
        if let Ok(n) = i32::try_from(n) {
            return Ok(n.into());
        }
    }
    let (ns, _, local) = element_names(ctx, &h);
    let doc = h.shared.borrow();
    let focusable = match (ns.as_str(), local.as_str()) {
        (XHTML_NS, "a" | "button" | "input" | "select" | "textarea" | "iframe" | "frame" | "object") => true, // E108-M5: frame
        (SVG_NS, "a") => true,
        (XHTML_NS, "summary") => doc.parent(h.id).is_some_and(|p| {
            doc.tag_name(p) == Some("details")
                && doc
                    .children(p)
                    .into_iter()
                    .find(|&c| doc.tag_name(c) == Some("summary"))
                    == Some(h.id)
        }),
        _ => false,
    };
    Ok(JsValue::from(if focusable { 0 } else { -1 }))
}

fn set_tab_index(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let n = args.first().cloned().unwrap_or_default().to_i32(ctx)?;
    attr_set(this, "tabindex", Some(&n.to_string()), ctx)
}

/// `click()`: a synthetic (untrusted) bubbling `click` `MouseEvent`; a
/// disabled form control ignores it.
/// shortcut: no activation behaviour (checkbox toggle, link navigation),
/// add it with the window shell's click defaults when a test needs it.
fn click(this: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let h = NodeHandle::from_this(this)?;
    let disabled = {
        let doc = h.shared.borrow();
        matches!(
            doc.tag_name(h.id),
            Some("button" | "input" | "select" | "textarea")
        ) && doc.get_attribute(h.id, "disabled").is_some()
    };
    if disabled {
        return Ok(JsValue::undefined());
    }
    let Some(ctor) = super::interfaces::ctor(ctx, "MouseEvent") else {
        return Ok(JsValue::undefined());
    };
    let init = boa_engine::object::ObjectInitializer::new(ctx)
        .property(
            js_string!("bubbles"),
            true,
            boa_engine::property::Attribute::all(),
        )
        .property(
            js_string!("cancelable"),
            true,
            boa_engine::property::Attribute::all(),
        )
        .property(
            js_string!("composed"),
            true,
            boa_engine::property::Attribute::all(),
        )
        .build();
    let ev: JsObject = ctor.construct(&[js_string!("click").into(), init.into()], None, ctx)?;
    super::event::dispatch(this, h.id.index(), Some(h), &ev, ctx);
    Ok(JsValue::undefined())
}

/// `innerText` getter (E109-M1): the rendered text collection steps (HTML
/// §3.2.7) over the styles scripts see, with the white space processing of
/// CSS Text §4.1 at each line's ends.
/// shortcut: a line ends only at a block boundary, a `<br>` or a preserved
/// newline (no wrapping), an inline-block is inline, and `capitalize` sees
/// one text node at a time; lay the text out when a page needs the lines as
/// drawn.
fn get_inner_text(this: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    use starfish_style::Display;
    let h = NodeHandle::from_this(this)?;
    let host = ctx.realm().host_defined();
    let Some(state) = host.get::<DomState>().filter(|s| std::rc::Rc::ptr_eq(&s.doc, &h.shared)) else {
        return Ok(str_val(&super::node::text_content(&h.shared.borrow(), h.id)));
    };
    let tree = state.animated(); // E139-M10
    let doc = h.shared.borrow();
    // Not being rendered: the element or one of its ancestors has no box.
    let mut at = Some(h.id);
    while let Some(n) = at.filter(|&n| matches!(doc.kind(n), NodeKind::Element(_))) {
        if tree.get(n).is_none_or(|s| s.display == Display::None) {
            return Ok(str_val(&super::node::text_content(&doc, h.id)));
        }
        at = doc.parent(n);
    }
    let mut pieces = Vec::new();
    rendered_text(&doc, &tree, h.id, &mut pieces);
    Ok(str_val(&join_rendered(&pieces)))
}

/// A piece of rendered text: a character (and whether CSS may collapse it),
/// or a number of required line breaks.
enum Piece {
    Char(char, bool),
    Breaks(u8),
}

fn rendered_text(doc: &Document, tree: &starfish_style::StyledTree, id: NodeId, out: &mut Vec<Piece>) {
    use starfish_style::{Display, Visibility};
    for c in doc.children(id) {
        match doc.kind(c) {
            NodeKind::Text(t) => {
                let Some(s) = tree.get(id).filter(|s| s.visibility == Visibility::Visible) else { continue };
                let (spaces, newlines) = (s.white_space.collapses(), !s.white_space.preserves_newlines());
                for ch in starfish_layout::transform_node_text(doc, tree, c, t).chars() {
                    out.push(match ch {
                        '\r' | '\n' if !newlines => Piece::Char('\n', false),
                        '\r' | '\n' => Piece::Char(' ', true),
                        ' ' | '\t' | '\x0c' if spaces => Piece::Char(' ', true),
                        ch => Piece::Char(ch, false),
                    });
                }
            }
            NodeKind::Element(e) => {
                let Some(s) = tree.get(c).filter(|s| s.display != Display::None) else { continue };
                let tag = e.name.as_str();
                if tag == "br" {
                    out.push(Piece::Char('\n', false));
                    continue;
                }
                if matches!(tag, "select" | "textarea" | "input" | "img" | "video" | "audio" | "canvas" | "iframe") {
                    continue;
                }
                let block = matches!(
                    s.display,
                    Display::Block | Display::Flex | Display::Grid | Display::Table | Display::TableCaption | Display::FlowRoot
                );
                let breaks = if tag == "p" { 2 } else { u8::from(block) };
                if breaks > 0 {
                    out.push(Piece::Breaks(breaks));
                }
                rendered_text(doc, tree, c, out);
                if breaks > 0 {
                    out.push(Piece::Breaks(breaks));
                }
                let next = std::iter::successors(doc.next_sibling(c), |&n| doc.next_sibling(n));
                let followed = |d: Display| next.clone().any(|n| tree.get(n).is_some_and(|s| s.display == d));
                if s.display == Display::TableCell && followed(Display::TableCell) {
                    out.push(Piece::Char('\t', false));
                } else if s.display == Display::TableRow && followed(Display::TableRow) {
                    out.push(Piece::Char('\n', false));
                }
            }
            _ => {}
        }
    }
}

/// The pieces as a string: collapsible spaces go after another one, at a
/// line's start and at its end; runs of required line breaks become the most
/// of them, and none at either end.
fn join_rendered(pieces: &[Piece]) -> String {
    let mut out = String::new();
    let mut breaks = 0u8; // pending required line breaks
    let mut line_start = true;
    let mut space = false; // a collapsible space is pending
    for p in pieces {
        match *p {
            Piece::Breaks(n) => {
                space = false;
                line_start = true;
                breaks = breaks.max(n);
            }
            Piece::Char(' ', true) => space |= !line_start,
            Piece::Char(ch, _) => {
                if breaks > 0 {
                    if !out.is_empty() {
                        out.extend(std::iter::repeat_n('\n', usize::from(breaks)));
                    }
                    breaks = 0;
                }
                if space && ch != '\n' {
                    out.push(' ');
                }
                space = false;
                out.push(ch);
                line_start = ch == '\n';
            }
        }
    }
    out
}

/// `innerText` setter: the text with each line break as a `<br>`.
fn set_inner_text(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let h = NodeHandle::from_this(this)?;
    let s = match args.first() {
        Some(v) if v.is_null() => String::new(),
        _ => arg_str(args, 0, ctx)?,
    };
    let (removed, added) = {
        let mut doc = h.shared.borrow_mut();
        let removed = doc.children(h.id);
        for &c in &removed {
            doc.detach(c);
        }
        let mut added = Vec::new();
        for (i, line) in s.split('\n').enumerate() {
            if i > 0 {
                let br = doc.create_element("br");
                doc.append_child(h.id, br);
                added.push(br);
            }
            if !line.is_empty() {
                let t = doc.create_text(line);
                doc.append_child(h.id, t);
                added.push(t);
            }
        }
        (removed, added)
    };
    super::observer::record_childlist(ctx, h.id, added, removed);
    Ok(JsValue::undefined())
}

// --- HTMLHyperlinkElementUtils (`<a>`, `<area>`) ---

/// The element's resolved `href` as a URL (`None`: no / unparsable href).
fn link_url(this: &JsValue, ctx: &mut Context) -> JsResult<Option<starfish_net::Url>> {
    let o = this
        .as_object()
        .ok_or_else(|| super::type_err("not an element"))?;
    let href = o
        .get(js_string!("href"), ctx)?
        .to_string(ctx)?
        .to_std_string_escaped();
    Ok(starfish_net::Url::parse(&href).ok())
}

fn link_get(
    this: &JsValue,
    ctx: &mut Context,
    f: fn(&starfish_net::Url) -> String,
) -> JsResult<JsValue> {
    Ok(str_val(
        &link_url(this, ctx)?.as_ref().map(f).unwrap_or_default(),
    ))
}

/// Apply `f` to the URL and write it back to `href` (no-op without a URL).
fn link_set(
    this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
    f: fn(&mut starfish_net::Url, &str),
) -> JsResult<JsValue> {
    let v = arg_str(args, 0, ctx)?;
    if let Some(mut url) = link_url(this, ctx)? {
        f(&mut url, &v);
        attr_set(this, "href", Some(url.as_str()), ctx)?;
    }
    Ok(JsValue::undefined())
}

fn get_protocol(this: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let url = link_url(this, ctx)?;
    Ok(str_val(
        &url.map_or(":".to_string(), |u| format!("{}:", u.scheme())),
    ))
}
fn set_protocol(this: &JsValue, a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    link_set(this, a, ctx, |u, v| {
        let _ = u.set_scheme(v.split(':').next().unwrap_or_default());
    })
}
fn get_host(this: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    link_get(this, ctx, |u| match (u.host_str(), u.port()) {
        (Some(h), Some(p)) => format!("{h}:{p}"),
        (h, _) => h.unwrap_or_default().to_string(),
    })
}
fn set_host(this: &JsValue, a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    link_set(this, a, ctx, |u, v| {
        let (host, port) = match v.rsplit_once(':') {
            Some((h, p)) if p.chars().all(|c| c.is_ascii_digit()) => (h, Some(p)),
            _ => (v, None),
        };
        if u.set_host(Some(host)).is_ok() {
            if let Some(p) = port.and_then(|p| p.parse::<u16>().ok()) {
                let _ = u.set_port(Some(p));
            }
        }
    })
}
fn get_hostname(this: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    link_get(this, ctx, |u| u.host_str().unwrap_or_default().to_string())
}
fn set_hostname(this: &JsValue, a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    link_set(this, a, ctx, |u, v| {
        let _ = u.set_host(Some(v));
    })
}
fn get_port(this: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    link_get(this, ctx, |u| {
        u.port().map(|p| p.to_string()).unwrap_or_default()
    })
}
fn set_port(this: &JsValue, a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    link_set(this, a, ctx, |u, v| {
        let digits: String = v.chars().take_while(char::is_ascii_digit).collect();
        let _ = u.set_port(if v.is_empty() {
            None
        } else {
            digits.parse().ok()
        });
    })
}
fn get_pathname(this: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    link_get(this, ctx, |u| u.path().to_string())
}
fn set_pathname(this: &JsValue, a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    link_set(this, a, ctx, |u, v| u.set_path(v))
}
fn get_search(this: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    link_get(this, ctx, |u| {
        u.query()
            .filter(|q| !q.is_empty())
            .map(|q| format!("?{q}"))
            .unwrap_or_default()
    })
}
fn set_search(this: &JsValue, a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    link_set(this, a, ctx, |u, v| {
        let v = v.strip_prefix('?').unwrap_or(v);
        u.set_query((!v.is_empty()).then_some(v));
    })
}
fn get_hash(this: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    link_get(this, ctx, |u| {
        u.fragment()
            .filter(|f| !f.is_empty())
            .map(|f| format!("#{f}"))
            .unwrap_or_default()
    })
}
fn set_hash(this: &JsValue, a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    link_set(this, a, ctx, |u, v| {
        let v = v.strip_prefix('#').unwrap_or(v);
        u.set_fragment((!v.is_empty()).then_some(v));
    })
}
fn get_username(this: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    link_get(this, ctx, |u| u.username().to_string())
}
fn set_username(this: &JsValue, a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    link_set(this, a, ctx, |u, v| {
        let _ = u.set_username(v);
    })
}
fn get_password(this: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    link_get(this, ctx, |u| u.password().unwrap_or_default().to_string())
}
fn set_password(this: &JsValue, a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    link_set(this, a, ctx, |u, v| {
        let _ = u.set_password(Some(v));
    })
}
fn get_origin(this: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    link_get(this, ctx, |u| u.origin().ascii_serialization())
}

// --- HTMLAnchorElement.text / HTMLOptionElement ---

fn get_text_content(this: &JsValue, _a: &[JsValue], _ctx: &mut Context) -> JsResult<JsValue> {
    let h = NodeHandle::from_this(this)?;
    let doc = h.shared.borrow();
    Ok(str_val(&super::node::text_content(&doc, h.id)))
}

fn set_text_content(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let o = this
        .as_object()
        .ok_or_else(|| super::type_err("not an element"))?;
    let v = arg_str(args, 0, ctx)?;
    o.set(js_string!("textContent"), JsString::from(v), false, ctx)?;
    Ok(JsValue::undefined())
}

/// ASCII white space stripped and collapsed.
pub(crate) fn collapse_ws(s: &str) -> String {
    s.split(['\t', '\n', '\x0c', '\r', ' '])
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// `option.text`: descendant text (not inside `<script>`), white space
/// stripped and collapsed.
fn option_text(doc: &Document, id: NodeId) -> String {
    fn walk(doc: &Document, id: NodeId, out: &mut String) {
        for c in doc.children(id) {
            match doc.kind(c) {
                NodeKind::Text(t) => out.push_str(t),
                NodeKind::Element(e) if e.name != "script" => walk(doc, c, out),
                _ => {}
            }
        }
    }
    let mut raw = String::new();
    walk(doc, id, &mut raw);
    collapse_ws(&raw)
}

fn get_option_text(this: &JsValue, _a: &[JsValue], _ctx: &mut Context) -> JsResult<JsValue> {
    let h = NodeHandle::from_this(this)?;
    let doc = h.shared.borrow();
    Ok(str_val(&option_text(&doc, h.id)))
}

fn get_option_label(this: &JsValue, _a: &[JsValue], _ctx: &mut Context) -> JsResult<JsValue> {
    let h = NodeHandle::from_this(this)?;
    let doc = h.shared.borrow();
    let v = doc.get_attribute(h.id, "label").map(str::to_string);
    Ok(str_val(&v.unwrap_or_else(|| option_text(&doc, h.id))))
}

fn set_option_label(this: &JsValue, a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    reflect_set(this, "label", a, ctx)
}

fn get_option_value(this: &JsValue, _a: &[JsValue], _ctx: &mut Context) -> JsResult<JsValue> {
    let h = NodeHandle::from_this(this)?;
    let doc = h.shared.borrow();
    let v = doc.get_attribute(h.id, "value").map(str::to_string);
    Ok(str_val(&v.unwrap_or_else(|| option_text(&doc, h.id))))
}

fn set_option_value(this: &JsValue, a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    reflect_set(this, "value", a, ctx)
}

/// The options of `select` in tree order (children and `<optgroup>` children).
pub(crate) fn select_options(doc: &Document, select: NodeId) -> Vec<NodeId> {
    let mut out = Vec::new();
    for c in doc.children(select) {
        match doc.tag_name(c) {
            Some("option") => out.push(c),
            Some("optgroup") => out.extend(
                doc.children(c)
                    .into_iter()
                    .filter(|&o| doc.tag_name(o) == Some("option")),
            ),
            _ => {}
        }
    }
    out
}

fn get_option_index(this: &JsValue, _a: &[JsValue], _ctx: &mut Context) -> JsResult<JsValue> {
    let h = NodeHandle::from_this(this)?;
    let doc = h.shared.borrow();
    let mut select = doc.parent(h.id);
    if select.is_some_and(|p| doc.tag_name(p) == Some("optgroup")) {
        select = select.and_then(|p| doc.parent(p));
    }
    let i = select
        .filter(|&s| doc.tag_name(s) == Some("select"))
        .and_then(|s| select_options(&doc, s).iter().position(|&o| o == h.id))
        .unwrap_or(0);
    Ok(JsValue::from(i as u32))
}

fn get_default_selected(this: &JsValue, _a: &[JsValue], _ctx: &mut Context) -> JsResult<JsValue> {
    Ok(attr_get(this, "selected")?.is_some().into())
}

fn set_default_selected(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let on = args.first().is_some_and(JsValue::to_boolean);
    attr_set(this, "selected", on.then_some(""), ctx)
}

#[cfg(test)]
mod e107_tests {
    use super::*;

    #[test]
    fn html_ints_parse_like_html() {
        assert_eq!(parse_html_int("  -3x"), Some(-3));
        assert_eq!(parse_html_int("+7"), Some(7));
        assert_eq!(parse_html_int("x"), None);
    }

    #[test]
    fn qualified_names_validate() {
        assert_eq!(validate_and_extract("", "a", is_element_name), Ok((None, "a")));
        assert_eq!(validate_and_extract("urn:x", "p:a", is_element_name), Ok((Some("p"), "a")));
        assert_eq!(validate_and_extract("", "p:a", is_element_name), Err("NamespaceError"));
        assert_eq!(
            validate_and_extract("urn:x", "xml:a", is_element_name),
            Err("NamespaceError")
        );
        assert_eq!(validate_and_extract("", "1a", is_element_name), Err("InvalidCharacterError"));
        assert!(is_element_name("ä") && !is_element_name("a>") && is_attribute_name("@click.x"));
    }
}
