//! Custom elements: the engine's side of `custom_elements.js` (E144-M2; first
//! made in E33-M3, E57-M1 and E107-M4). The DOM mutators say what they did
//! ([`react_childlist`], [`react_attribute_changed`], [`react_cloned`]); this
//! finds the custom elements concerned and hands the reactions to the shim,
//! which keeps the definitions and the reaction queues.
//!
//! The queues run at the end of each DOM operation, as `[CEReactions]` asks.
// shortcut: the document is parsed before its scripts run, so an element of the
// source is upgraded when its name is defined, never constructed by the parser.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

use boa_engine::object::builtins::JsArray;
use boa_engine::object::ObjectInitializer;
use boa_engine::{
    Context, Finalize, JsArgs, JsObject, JsResult, JsString, JsValue, NativeFunction,
    Trace,
};
use starfish_dom::{Document, NodeId, NodeKind};

use super::{type_err, wrap_node, DomState, NodeHandle};

const SHIM: &str = include_str!("custom_elements.js");

/// The custom elements of a realm (in `DomState`).
#[derive(Default, Trace, Finalize)]
pub(crate) struct Registry {
    /// `{ react, reactOne, create, superCall }` of the shim.
    hooks: boa_gc::GcRefCell<Option<JsObject>>,
    /// The names defined (what `customElements.define` got first).
    #[unsafe_ignore_trace]
    names: RefCell<HashSet<String>>,
    /// The elements with a definition, by `NodeId::index`.
    elements: boa_gc::GcRefCell<HashMap<u32, Tracked>>,
    /// The `is` of elements `createElement` made.
    #[unsafe_ignore_trace]
    is: RefCell<HashMap<u32, String>>,
}

/// Where a custom element was when last told.
#[derive(Clone, Trace, Finalize)]
struct Tracked {
    #[unsafe_ignore_trace]
    connected: bool,
    /// Its `Document` wrapper.
    document: JsObject,
}

fn with<R>(ctx: &Context, f: impl FnOnce(&Registry, &DomState) -> R) -> Option<R> {
    ctx.realm().host_defined().get::<DomState>().map(|s| f(&s.custom, s))
}

/// Is there anything to react to? (Cheap: most pages have no custom elements.)
pub(crate) fn active(ctx: &Context) -> bool {
    with(ctx, |r, _| !r.names.borrow().is_empty() || !r.elements.borrow().is_empty())
        .unwrap_or(false)
}

fn call(ctx: &mut Context, hook: &str, args: &[JsValue]) -> JsResult<JsValue> {
    let hooks = with(ctx, |r, _| r.hooks.borrow().clone()).flatten();
    let hooks = hooks.ok_or_else(|| type_err("no custom element registry"))?;
    let f = hooks.get(JsString::from(hook), ctx)?;
    let f = f.as_callable().ok_or_else(|| type_err("not a hook"))?;
    f.call(&JsValue::undefined(), args, ctx)
}

/// `node` and all below it, shadow trees too, in shadow-including tree order.
fn subtree(doc: &Document, node: NodeId) -> Vec<NodeId> {
    let (mut out, mut stack) = (Vec::new(), vec![node]);
    while let Some(n) = stack.pop() {
        out.push(n);
        stack.extend(doc.children(n).into_iter().rev());
        stack.extend(doc.shadow_root(n));
    }
    out
}

/// The document `node` is connected to.
fn document_of(doc: &Document, node: NodeId) -> Option<NodeId> {
    let top = std::iter::successors(Some(node), |&n| doc.parent(n)).last()?;
    matches!(doc.kind(top), NodeKind::Document).then_some(top)
}

/// The local name and the `is` of the HTML element `node`.
fn names_of(r: &Registry, s: &DomState, doc: &Document, node: NodeId) -> Option<(String, String)> {
    let tag = doc.tag_name(node)?;
    if super::interfaces::element_ns(s, doc, node) != super::interfaces::XHTML_NS {
        return None;
    }
    let is = r.is.borrow().get(&node.index()).cloned();
    let is = is.or_else(|| doc.get_attribute(node, "is").map(str::to_string));
    Some((tag.to_string(), is.unwrap_or_default()))
}

/// The `is` of `node` when a definition may fit it that it does not have yet.
fn candidate(r: &Registry, s: &DomState, doc: &Document, node: NodeId) -> Option<String> {
    if r.elements.borrow().contains_key(&node.index()) {
        return None;
    }
    let (local, is) = names_of(r, s, doc, node)?;
    let names = r.names.borrow();
    (names.contains(&local) || names.contains(&is)).then_some(is)
}

/// What a mutation did to an element.
type Reaction = (NodeId, &'static str, Vec<JsValue>);

fn react(ctx: &mut Context, mut reactions: Vec<Reaction>) {
    if reactions.is_empty() {
        return;
    }
    if let [(node, kind, args)] = &mut reactions[..] {
        let Ok(el) = wrap_node(*node, ctx) else { return };
        let mut entry = vec![el.into(), JsString::from(*kind).into()];
        entry.append(args);
        if let Err(e) = call(ctx, "reactOne", &entry) {
            super::script::record_throw(ctx, &e);
        }
        return;
    }
    let mut list = Vec::with_capacity(reactions.len());
    for (node, kind, args) in reactions {
        let Ok(el) = wrap_node(node, ctx) else { continue };
        let mut entry = vec![el.into(), JsString::from(kind).into()];
        entry.extend(args);
        list.push(JsArray::from_iter(entry, ctx).into());
    }
    let list = JsArray::from_iter(list, ctx);
    if let Err(e) = call(ctx, "react", &[list.into()]) {
        super::script::record_throw(ctx, &e);
    }
}

/// The reactions of the custom elements at or below `node`, which was put in,
/// moved or taken out; `adopter`: the document that took it without a place.
fn moved(ctx: &mut Context, node: NodeId, adopter: Option<&JsObject>, out: &mut Vec<Reaction>) {
    let Ok(shared) = super::doc_state_shared(ctx) else { return };
    let (nodes, document, main) = {
        let doc = shared.borrow();
        (subtree(&doc, node), document_of(&doc, node), doc.root())
    };
    let wrapper = document.and_then(|d| wrap_node(d, ctx).ok());
    let now = adopter.or(wrapper.as_ref());
    with(ctx, |r, s| {
        let doc = shared.borrow();
        for n in nodes {
            let mut elements = r.elements.borrow_mut();
            if let Some(t) = elements.get_mut(&n.index()) {
                if t.connected {
                    out.push((n, "disconnected", Vec::new()));
                }
                if let Some(d) = now.filter(|d| **d != t.document) {
                    out.push((n, "adopted", vec![t.document.clone().into(), d.clone().into()]));
                    t.document = d.clone();
                }
                t.connected = document.is_some();
                if t.connected {
                    out.push((n, "connected", Vec::new()));
                }
                continue;
            }
            drop(elements);
            if document == Some(main) {
                if let Some(is) = candidate(r, s, &doc, n) {
                    out.push((n, "upgrade", vec![JsString::from(is).into()]));
                }
            }
        }
    });
}

/// Children of a node changed: `added` are in place, `removed` are out.
pub(crate) fn react_childlist(ctx: &mut Context, added: &[NodeId], removed: &[NodeId]) {
    let mut out = Vec::new();
    for &n in removed.iter().chain(added) {
        moved(ctx, n, None, &mut out);
    }
    react(ctx, out);
}

/// E232-M2: `node` was moved by `moveBefore()`.
pub(crate) fn react_moved(ctx: &mut Context, node: NodeId) {
    let mut out = Vec::new();
    moved(ctx, node, None, &mut out);
    // In the document before and after it: one reaction, where there is a callback for it.
    let left: Vec<NodeId> = out.iter().filter(|r| r.1 == "disconnected").map(|r| r.0).collect();
    out.retain(|r| r.1 != "disconnected");
    for r in &mut out {
        if r.1 == "connected" && left.contains(&r.0) {
            r.1 = "connectedMove";
        }
    }
    react(ctx, out);
}

/// `document.adoptNode(node)`.
pub(crate) fn react_adopted(ctx: &mut Context, node: NodeId, document: &JsObject) {
    if !active(ctx) {
        return;
    }
    let mut out = Vec::new();
    moved(ctx, node, Some(document), &mut out);
    react(ctx, out);
}

/// `node` was cloned (or imported) from `source`: elements of the document
/// are upgraded at once, those of a template's content are inert.
pub(crate) fn react_cloned(ctx: &mut Context, node: NodeId, source: Option<NodeId>) {
    if !active(ctx) {
        return;
    }
    let Ok(shared) = super::doc_state_shared(ctx) else { return };
    let out = with(ctx, |r, s| {
        let doc = shared.borrow();
        if let Some(from) = source {
            let is = r.is.borrow().get(&from.index()).cloned();
            is.map(|is| r.is.borrow_mut().insert(node.index(), is));
            let top = std::iter::successors(Some(from), |&n| doc.parent(n)).last();
            if top.is_some_and(|t| doc.is_template_content(t)) {
                return Vec::new();
            }
        }
        let fits = |n| Some((n, "upgrade", vec![JsString::from(candidate(r, s, &doc, n)?).into()]));
        subtree(&doc, node).into_iter().filter_map(fits).collect()
    });
    react(ctx, out.unwrap_or_default());
}

/// E154-M3: `added` was parsed into a tree that is not the document's: a script's markup
/// is upgraded there too, but not in a template.
pub(crate) fn react_parsed(ctx: &mut Context, added: &[NodeId]) {
    if !active(ctx) {
        return;
    }
    for &node in added {
        let Ok(shared) = super::doc_state_shared(ctx) else { return };
        let inert = {
            let doc = shared.borrow();
            let top = std::iter::successors(Some(node), |&n| doc.parent(n)).last();
            top.is_none_or(|t| doc.is_template_content(t) || matches!(doc.kind(t), NodeKind::Document))
        };
        if !inert {
            react_cloned(ctx, node, None);
        }
    }
}

fn tracked(ctx: &Context, id: NodeId) -> bool {
    with(ctx, |r, _| r.elements.borrow().contains_key(&id.index())).unwrap_or(false)
}

/// The attribute `name` (of namespace `ns`, `""` for none) of `id` went from
/// `old` to `new`; `None`: absent.
pub(crate) fn react_attribute_ns(
    ctx: &mut Context,
    id: NodeId,
    name: &str,
    ns: &str,
    old: Option<String>,
    new: Option<String>,
) {
    if !tracked(ctx, id) {
        return;
    }
    let (_, local) = super::interfaces::split_qname(name, !ns.is_empty());
    let opt = |s: Option<&str>| s.map_or(JsValue::null(), |s| JsString::from(s).into());
    let ns = opt(Some(ns).filter(|ns| !ns.is_empty()));
    let args = vec![JsString::from(local).into(), opt(old.as_deref()), opt(new.as_deref()), ns];
    react(ctx, vec![(id, "attributeChanged", args)]);
}

pub(crate) fn react_attribute_changed(
    ctx: &mut Context,
    id: NodeId,
    name: &str,
    old: Option<String>,
    new: Option<String>,
) {
    // E108-M5: a `<details>` that opens or closes queues its `toggle`; E143-M1:
    // one that gets a name may have to close. E143-M2: media and tracks load.
    let hook = with(ctx, |_, s| {
        let doc = s.doc.borrow();
        let told = match (doc.tag_name(id)?, &*name.to_ascii_lowercase()) {
            ("details", "open") => old.is_some() != new.is_some(),
            ("details", "name") => doc.get_attribute(id, "open").is_some(),
            (_, "popover") => doc.is_popover_open(id), // E154-M4
            ("video" | "audio" | "track", "src") => new.is_some(),
            _ => false,
        };
        s.toggle_hook.borrow().clone().filter(|_| told)
    });
    if let Some(hook) = hook.flatten() {
        if let Ok(el) = wrap_node(id, ctx) {
            let open = name.eq_ignore_ascii_case("open").then_some(new.is_some());
            let open = open.map_or_else(JsValue::undefined, JsValue::from);
            let was = old.as_deref().map_or_else(JsValue::null, |s| JsString::from(s).into());
            let args = [el.into(), open, JsString::from(name).into(), was];
            let _ = hook.call(&JsValue::undefined(), &args, ctx);
        }
    }
    // E154-M3
    if name.eq_ignore_ascii_case("disabled") && old.is_some() != new.is_some() && active(ctx) {
        let inside = with(ctx, |_, s| {
            let doc = s.doc.borrow();
            let all = if doc.tag_name(id) == Some("fieldset") { subtree(&doc, id) } else { Vec::new() };
            all.into_iter().filter(|n| *n != id && doc.is_form_custom(*n)).collect::<Vec<_>>()
        });
        react(ctx, inside.unwrap_or_default().into_iter().map(|n| (n, "formDisabled", Vec::new())).collect());
    }
    if !tracked(ctx, id) {
        return;
    }
    let known = with(ctx, |_, s| s.attr_ns.borrow().get(&(id.index(), name.into())).cloned());
    react_attribute_ns(ctx, id, name, &known.flatten().unwrap_or_default(), old, new);
}

/// The node `old` of `from` moved to the current realm's document as `new`
/// (`frames::adopt`). Whether it is a custom element.
pub(crate) fn adopted(ctx: &Context, from: &DomState, old: NodeId, new: NodeId) -> bool {
    let is = from.custom.is.borrow_mut().remove(&old.index());
    let tracked = from.custom.elements.borrow_mut().remove(&old.index());
    let custom = tracked.is_some();
    with(ctx, |r, _| {
        is.map(|is| r.is.borrow_mut().insert(new.index(), is));
        tracked.map(|t| r.elements.borrow_mut().insert(new.index(), t));
    });
    custom
}

/// The constructor of the HTML element interface `args[1]`, called with the
/// `new.target` `args[0]` (`super()` in a custom element class).
pub(crate) fn construct(_this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    call(ctx, "superCall", args)
}

/// `document.createElement(name, { is })` for a defined custom element.
pub(crate) fn create_defined(name: &str, is: &str, ctx: &mut Context) -> Option<JsObject> {
    let defined = with(ctx, |r, _| {
        let names = r.names.borrow();
        names.contains(name) || names.contains(is)
    });
    if defined != Some(true) {
        return None;
    }
    let made = call(ctx, "create", &[JsString::from(name).into(), JsString::from(is).into()]);
    made.ok()?.as_object()
}

/// Remember the `is` of the element `createElement` just made.
pub(crate) fn set_is(ctx: &Context, id: NodeId, is: &str) {
    if !is.is_empty() {
        with(ctx, |r, _| r.is.borrow_mut().insert(id.index(), is.to_string()));
    }
}

/// Install `customElements`.
pub(crate) fn install(ctx: &mut Context) {
    if let Err(e) = try_install(ctx) {
        debug_assert!(false, "custom elements shim failed: {e}");
    }
}

fn try_install(ctx: &mut Context) -> JsResult<()> {
    let shim = ctx.eval_shared(SHIM)?;
    let shim = shim.as_callable().ok_or_else(|| type_err("not a function"))?;
    let natives: [(&str, super::NativeFn); 11] = [
        ("report", super::report::report_error),
        ("htmlInterface", html_interface),
        ("create", create),
        ("track", track),
        ("attributes", super::members::attribute_list),
        ("defined", defined),
        ("upgrade", upgrade),
        ("state", set_state), // E154-M3
        ("form", form_of),
        ("disabled", is_disabled),
        ("shadow", shadow_of),
    ];
    let mut native = ObjectInitializer::new(ctx);
    for (name, f) in natives {
        native.function(NativeFunction::from_fn_ptr(f), JsString::from(name), 1);
    }
    let private = super::private(native.context())?;
    native.property(boa_engine::js_string!("private"), private, Default::default());
    let native = native.build();
    let hooks = shim.call(&JsValue::undefined(), &[native.into()], ctx)?.as_object();
    with(ctx, |r, _| *r.hooks.borrow_mut() = hooks);
    Ok(())
}

fn html_interface(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let name = super::node::arg_str(args, 0, ctx)?;
    Ok(JsString::from(super::interfaces::html_interface(&name)).into())
}

/// `create(name, is)`: a plain element of the document.
fn create(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let name = super::node::arg_str(args, 0, ctx)?;
    let is = super::node::arg_str(args, 1, ctx)?;
    let shared = super::doc_state_shared(ctx)?;
    let id = shared.borrow_mut().create_element(&name);
    super::members::note_element_ns(ctx, id, super::interfaces::XHTML_NS);
    super::script::created(ctx, &shared.borrow(), id);
    set_is(ctx, id, &is);
    Ok(wrap_node(id, ctx)?.into())
}

/// `track(el)`: `el` has a definition now. Whether it is connected.
fn track(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let el = super::node::arg_node(args, 0)?;
    let (document, main) = {
        let doc = el.shared.borrow();
        (document_of(&doc, el.id), doc.root())
    };
    let connected = document.is_some();
    let document = wrap_node(document.unwrap_or(main), ctx)?;
    with(ctx, |r, _| {
        r.elements.borrow_mut().insert(el.id.index(), Tracked { connected, document });
    });
    Ok(connected.into())
}

/// `defined(name, local)`: `name` is defined now; the elements it upgrades.
fn defined(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let name = super::node::arg_str(args, 0, ctx)?;
    let local = super::node::arg_str(args, 1, ctx)?;
    let shared = super::doc_state_shared(ctx)?;
    let found = with(ctx, |r, s| {
        r.names.borrow_mut().insert(name.clone());
        let doc = shared.borrow();
        let fits = |n: &NodeId| {
            doc.tag_name(*n) == Some(&local)
                && names_of(r, s, &doc, *n).is_some_and(|(_, is)| local == name || is == name)
        };
        subtree(&doc, doc.root()).into_iter().filter(fits).collect::<Vec<_>>()
    });
    super::node::nodes_to_array(&found.unwrap_or_default(), ctx)
}

/// E154-M3: `state(el, what, value)`: what custom element `el` says of itself
/// ([`starfish_dom::CustomState`]). `form` is the first (`value`: its class is
/// form-associated), `defined` the last of an upgrade, `undefined` takes all back.
fn set_state(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let el = super::node::arg_node(args, 0)?;
    let what = super::node::arg_str(args, 1, ctx)?;
    let value = args.get_or_undefined(2);
    let on = value.to_boolean();
    let mut list = Vec::new();
    if let Some(array) = value.as_object().and_then(|o| JsArray::from_object(o).ok()) {
        for i in 0..array.length(ctx)? {
            let item = array.get(i, ctx)?;
            list.push(if item.is_null() { None } else { Some(item.to_string(ctx)?.to_std_string_lossy()) });
        }
    }
    el.shared.borrow_mut().update_control_state(el.id, |s| {
        if what == "undefined" {
            s.custom = None;
            return;
        }
        let custom = s.custom.get_or_insert_default();
        match &*what {
            "form" => custom.form = on,
            "defined" => custom.defined = true,
            "invalid" => custom.invalid = on,
            "states" => custom.states = list.into_iter().flatten().collect(),
            // Name, value, name, value, …
            _ => custom.entries = list.chunks_exact(2).map(|e| (e[0].clone(), e[1].clone())).collect(),
        }
    });
    Ok(JsValue::undefined())
}

/// `form(el)`: the form that owns it, or null.
fn form_of(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let el = super::node::arg_node(args, 0)?;
    let form = el.shared.borrow().form_owner(el.id);
    form.map_or(Ok(JsValue::null()), |f| Ok(wrap_node(f, ctx)?.into()))
}

fn is_disabled(_t: &JsValue, args: &[JsValue], _: &mut Context) -> JsResult<JsValue> {
    let el = super::node::arg_node(args, 0)?;
    let disabled = el.shared.borrow().form_disabled(el.id);
    Ok(disabled.into())
}

/// `shadow(el)`: its shadow root, a closed one too.
fn shadow_of(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let el = super::node::arg_node(args, 0)?;
    let root = el.shared.borrow().shadow_root(el.id);
    root.map_or(Ok(JsValue::null()), |r| Ok(wrap_node(r, ctx)?.into()))
}

/// E154-M3: what the forms ask of custom elements (`custom_elements.js`); undefined
/// before `customElements` is there.
pub(crate) fn forms(_t: &JsValue, _: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    match with(ctx, |r, _| r.hooks.borrow().clone()).flatten() {
        Some(hooks) => hooks.get(boa_engine::js_string!("forms"), ctx),
        None => Ok(JsValue::undefined()),
    }
}

/// `customElements.upgrade(root)`.
fn upgrade(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let root: NodeHandle = super::node::arg_node(args, 0)?;
    react_cloned(ctx, root.id, None);
    Ok(JsValue::undefined())
}
