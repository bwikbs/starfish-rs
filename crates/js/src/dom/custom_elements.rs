//! E33-M3 custom elements (MVP): `customElements.define` + upgrade of existing
//! matching elements with their `connectedCallback`.
//!
//! Scope: `define(name, ctor)` records the constructor in [`DomState`] and, at
//! define time, walks the light DOM for already-parsed elements whose tag equals
//! `name`, invoking each constructor's `connectedCallback` (with the element
//! wrapper as `this`) during the one-shot script run — i.e. before the render
//! snapshot. `get(name)` returns the stored ctor (or undefined). Upgrade only
//! covers elements present at define time.
//!
//! E57-M1 extends the upgrade path with custom-element reactions:
//! `observedAttributes` + `attributeChangedCallback` (on upgrade and on
//! `setAttribute`/`removeAttribute` during the run) and `disconnectedCallback`
//! (on removal). Still deferred: reaction-queue ordering subtleties, `:defined`,
//! `adoptedCallback`, and constructor-bound `this`.

use boa_engine::object::ObjectInitializer;
use boa_engine::{js_string, Context, JsObject, JsResult, JsString, JsValue, NativeFunction};

use super::{wrap_node, DomState};
use starfish_dom::NodeId;

/// A valid custom-element name must contain a `-` (lenient MVP check; the full
/// spec name grammar is not enforced).
fn is_valid_name(name: &str) -> bool {
    name.contains('-')
}

/// Call `ctor.prototype.<cb_name>` (if present + callable) with the element
/// `id` wrapped as `this` and `args`. A throwing callback is swallowed so one
/// bad component does not abort the upgrade pass / render (mirrors event
/// dispatch). Returns `Ok(())` (no-op) when the callback is absent. // E57-M1
fn call_proto_callback(
    id: NodeId,
    ctor: &JsObject,
    cb_name: &str,
    args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<()> {
    let proto = ctor.get(js_string!("prototype"), ctx)?;
    let Some(proto) = proto.as_object() else {
        return Ok(());
    };
    let cb = proto.get(JsString::from(cb_name), ctx)?;
    let Some(cb) = cb.as_object().filter(|o| o.is_callable()) else {
        return Ok(());
    };
    let el = wrap_node(id, ctx)?;
    let _ = cb.call(&JsValue::from(el), args, ctx);
    Ok(())
}

/// Read the ctor's static `observedAttributes` as a `Vec<String>` (lowercased
/// to match arena attr names). Non-array / missing → empty. // E57-M1
fn read_observed_attributes(ctor: &JsObject, ctx: &mut Context) -> Vec<String> {
    let Ok(val) = ctor.get(js_string!("observedAttributes"), ctx) else {
        return Vec::new();
    };
    let Some(arr) = val.as_object().filter(|o| o.is_array()) else {
        return Vec::new();
    };
    let len = arr
        .get(js_string!("length"), ctx)
        .ok()
        .and_then(|v| v.to_length(ctx).ok())
        .unwrap_or(0);
    let mut out = Vec::new();
    for i in 0..len {
        if let Ok(item) = arr.get(i, ctx) {
            if let Ok(s) = item.to_string(ctx) {
                out.push(s.to_std_string_escaped().to_ascii_lowercase());
            }
        }
    }
    out
}

/// Upgrade one element: per the spec, fire `attributeChangedCallback(name,
/// null, value)` for each currently-present observed attribute, THEN
/// `connectedCallback`. // E57-M1
fn upgrade_element(id: NodeId, ctor: &JsObject, ctx: &mut Context) -> boa_engine::JsResult<()> {
    // E107-M4: run the constructor on the existing element (`HTMLElement()`
    // returns it); a throwing constructor leaves the element un-upgraded.
    set_upgrading(ctx, Some(id));
    let built = ctor.construct(&[], None, ctx);
    set_upgrading(ctx, None);
    if built.is_err() {
        return Ok(());
    }
    let observed = read_observed_attributes(ctor, ctx);
    for name in observed {
        let current = {
            let host = ctx.realm().host_defined();
            let Some(state) = host.get::<DomState>() else {
                return Ok(());
            };
            let v = state.doc.borrow().get_attribute(id, &name).map(str::to_owned);
            v
        };
        if let Some(value) = current {
            let args = [
                JsString::from(name).into(),
                JsValue::null(),
                JsString::from(value).into(),
                JsValue::null(), // E111-M3: the namespace
            ];
            call_proto_callback(id, ctor, "attributeChangedCallback", &args, ctx)?;
        }
    }
    call_proto_callback(id, ctor, "connectedCallback", &[], ctx)
}

fn set_upgrading(ctx: &Context, id: Option<NodeId>) {
    if let Some(state) = ctx.realm().host_defined().get::<DomState>() {
        state.ce_upgrading.set(id);
    }
}

/// E107-M4: the `HTMLElement` constructor body (`super()` in a custom element
/// class): the element being upgraded, else a new element named by the
/// definition whose constructor is `new_target`.
pub(crate) fn construct(_this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let illegal = || super::type_err("Illegal constructor");
    let nt = args
        .first()
        .and_then(JsValue::as_object)
        .ok_or_else(illegal)?;
    let (upgrading, name, shared) = {
        let host = ctx.realm().host_defined();
        let state = host.get::<DomState>().ok_or_else(illegal)?;
        let name = state
            .custom_elements
            .borrow()
            .iter()
            .find(|(_, c)| **c == nt)
            .map(|(n, _)| n.clone());
        (state.ce_upgrading.take(), name, state.doc.clone())
    };
    let id = match (upgrading, name) {
        (Some(id), _) => id,
        (None, Some(name)) => {
            let id = shared.borrow_mut().create_element(&name);
            if let Some(state) = ctx.realm().host_defined().get::<DomState>() {
                state
                    .element_ns
                    .borrow_mut()
                    .insert(id.index(), super::interfaces::XHTML_NS.to_string());
            }
            id
        }
        (None, None) => return Err(illegal()),
    };
    Ok(wrap_node(id, ctx)?.into())
}

/// E107-M4: `document.createElement(name)` for a defined custom element runs
/// its constructor (`None`: not defined, or the constructor threw / returned
/// a non-node — the caller makes a plain element).
pub(crate) fn create_defined(name: &str, ctx: &mut Context) -> Option<JsValue> {
    let ctor = {
        let host = ctx.realm().host_defined();
        let state = host.get::<DomState>()?;
        let c = state.custom_elements.borrow().get(name).cloned();
        c
    }?;
    let made = ctor.construct(&[], None, ctx).ok()?;
    made.downcast_ref::<super::NodeHandle>()?;
    Some(made.into())
}

/// E57-M1 reaction: after mutating `name` on element `id` via
/// `setAttribute`/`removeAttribute`, if `id`'s tag is a defined custom element
/// observing `name`, fire `attributeChangedCallback(name, old, new)`. `old`/`new`
/// are `None` for absent. No-op otherwise.
pub(crate) fn react_attribute_changed(
    ctx: &mut Context,
    id: NodeId,
    name: &str,
    old: Option<String>,
    new: Option<String>,
) {
    let name = name.to_ascii_lowercase();
    let ctor = {
        let host = ctx.realm().host_defined();
        let Some(state) = host.get::<DomState>() else {
            return;
        };
        let tag = match state.doc.borrow().tag_name(id) {
            Some(t) => t.to_owned(),
            None => return,
        };
        // E108-M5: a `<details>` that opens or closes queues its `toggle`.
        let hook = state.toggle_hook.borrow().clone();
        // E143-M1: one that gets a name may have to close.
        let opened = (name == "open").then_some(new.is_some());
        let told = match opened {
            Some(_) => old.is_some() != new.is_some(),
            None => name == "name" && state.doc.borrow().get_attribute(id, "open").is_some(),
        };
        let told = match tag.as_str() {
            "details" => told,
            "video" | "audio" | "track" => name == "src" && new.is_some(), // E143-M2
            _ => false,
        };
        if let Some(hook) = hook.filter(|_| told) {
            drop(host);
            if let Ok(el) = wrap_node(id, ctx) {
                let opened = opened.map_or_else(JsValue::undefined, JsValue::from);
                let _ = hook.call(&JsValue::undefined(), &[el.into(), opened], ctx);
            }
            return; // no custom element has such a name
        }
        let found = state.custom_elements.borrow().get(&tag).cloned();
        match found {
            Some(c) => c,
            None => return,
        }
    };
    if !read_observed_attributes(&ctor, ctx).iter().any(|a| a == &name) {
        return;
    }
    let to_val = |o: Option<String>| o.map(|s| JsString::from(s).into()).unwrap_or(JsValue::null());
    // E111-M3: the namespace (`null`: these are not namespaced attributes).
    let args = [JsString::from(name).into(), to_val(old), to_val(new), JsValue::null()];
    let _ = call_proto_callback(id, &ctor, "attributeChangedCallback", &args, ctx);
}

/// E57-M1 reaction: after detaching element `id` from the tree, if its tag is a
/// defined custom element, fire `disconnectedCallback()`. No-op otherwise.
/// (MVP: only the directly-removed element, not deep descendants.)
pub(crate) fn react_disconnected(ctx: &mut Context, id: NodeId) {
    let ctor = {
        let host = ctx.realm().host_defined();
        let Some(state) = host.get::<DomState>() else {
            return;
        };
        let tag = match state.doc.borrow().tag_name(id) {
            Some(t) => t.to_owned(),
            None => return,
        };
        let found = state.custom_elements.borrow().get(&tag).cloned();
        match found {
            Some(c) => c,
            None => return,
        }
    };
    let _ = call_proto_callback(id, &ctor, "disconnectedCallback", &[], ctx);
}

/// E107-M4 reaction: after inserting `id`, fire `connectedCallback()` on each
/// defined custom element in its subtree (tree order) when it is now in the
/// document.
/// shortcut: no reaction queue, no upgrade of not-yet-constructed elements
/// (innerHTML-made ones) and nothing inside shadow trees; add them with a
/// real custom element reaction stack.
pub(crate) fn react_connected(ctx: &mut Context, id: NodeId) {
    let todo: Vec<(NodeId, JsObject)> = {
        let host = ctx.realm().host_defined();
        let Some(state) = host.get::<DomState>() else {
            return;
        };
        let registry = state.custom_elements.borrow();
        if registry.is_empty() {
            return;
        }
        let doc = state.doc.borrow();
        let mut top = id;
        while let Some(p) = doc.parent(top) {
            top = p;
        }
        if !matches!(doc.kind(top), starfish_dom::NodeKind::Document) {
            return;
        }
        let mut out = Vec::new();
        let mut stack = vec![id];
        while let Some(n) = stack.pop() {
            if let Some(c) = doc.tag_name(n).and_then(|t| registry.get(t)) {
                out.push((n, c.clone()));
            }
            stack.extend(doc.children(n).into_iter().rev());
        }
        out
    };
    for (n, ctor) in todo {
        let _ = call_proto_callback(n, &ctor, "connectedCallback", &[], ctx);
    }
}

/// Build the global `customElements` object: `define` / `get` / `whenDefined`.
pub(crate) fn build(ctx: &mut Context) -> JsObject {
    let mut init = ObjectInitializer::new(ctx);

    // define(name, ctor) -> undefined
    init.function(
        NativeFunction::from_fn_ptr(define),
        js_string!("define"),
        2,
    );
    // get(name) -> ctor | undefined
    init.function(NativeFunction::from_fn_ptr(get), js_string!("get"), 1);
    // whenDefined(name) -> undefined  (MVP: never resolves; non-blocking)
    init.function(
        NativeFunction::from_fn_ptr(when_defined),
        js_string!("whenDefined"),
        1,
    );

    init.build()
}

/// `customElements.define(name, ctor)`.
fn define(_this: &JsValue, args: &[JsValue], ctx: &mut Context) -> boa_engine::JsResult<JsValue> {
    let name = match args.first() {
        Some(v) => v.to_string(ctx)?.to_std_string_escaped().to_ascii_lowercase(),
        None => return Ok(JsValue::undefined()),
    };
    let Some(ctor) = args.get(1).and_then(JsValue::as_object) else {
        return Ok(JsValue::undefined());
    };
    if !is_valid_name(&name) {
        return Ok(JsValue::undefined());
    }

    // Record the constructor (last definition wins; no `:defined`/redefine guard).
    {
        let host = ctx.realm().host_defined();
        let Some(state) = host.get::<DomState>() else {
            return Ok(JsValue::undefined());
        };
        state
            .custom_elements
            .borrow_mut()
            .insert(name.clone(), ctor.clone());
    }

    // Collect matching element ids, then DROP the doc borrow before invoking any
    // JS callback (connectedCallback can mutate the doc, e.g. attachShadow).
    let matches: Vec<NodeId> = {
        let host = ctx.realm().host_defined();
        let Some(state) = host.get::<DomState>() else {
            return Ok(JsValue::undefined());
        };
        let doc = state.doc.borrow();
        (0..doc.node_count())
            .map(NodeId::from_index)
            .filter(|&id| doc.tag_name(id) == Some(name.as_str()))
            .collect()
    };

    for id in matches {
        upgrade_element(id, &ctor, ctx)?;
    }
    Ok(JsValue::undefined())
}

/// `customElements.get(name)` -> the stored constructor, or undefined.
fn get(_this: &JsValue, args: &[JsValue], ctx: &mut Context) -> boa_engine::JsResult<JsValue> {
    let name = match args.first() {
        Some(v) => v.to_string(ctx)?.to_std_string_escaped().to_ascii_lowercase(),
        None => return Ok(JsValue::undefined()),
    };
    let host = ctx.realm().host_defined();
    let Some(state) = host.get::<DomState>() else {
        return Ok(JsValue::undefined());
    };
    let ctor = state.custom_elements.borrow().get(&name).cloned();
    Ok(ctor
        .map(JsValue::from)
        .unwrap_or_else(JsValue::undefined))
}

/// `customElements.whenDefined(name)` — MVP stub: returns undefined (the crate
/// has no Promise-construction helper to mirror, and a never-resolving Promise
/// would be a worse lie). Non-blocking either way.
fn when_defined(
    _this: &JsValue,
    _args: &[JsValue],
    _ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    Ok(JsValue::undefined())
}
