//! `Node` / `Element` instance methods + accessors on the shared `Node` class.
//! Element-only members check the node kind and return `null` / no-op for
//! non-elements. Every method downcasts `this`, takes a single short borrow of
//! the arena, and never panics on the script path.

use boa_engine::class::ClassBuilder;
use boa_engine::object::builtins::JsArray;
use boa_engine::object::ObjectInitializer;
use boa_engine::{js_string, Context, JsNativeError, JsResult, JsString, JsValue};
use starfish_dom::{Document, NodeId, NodeKind, ShadowFlags, ShadowMode};

use super::select::{matches_selector, selector_arg, selectors_or_throw};
use super::{accessor, method, wrap_node, wrap_opt, NodeHandle, SharedDoc};

pub(crate) fn init(class: &mut ClassBuilder<'_>) {
    method(class, "focus", 0, focus); // E81-M2
    method(class, "blur", 0, blur); // E81-M2
    // Read accessors (re-resolve against the live tree each access).
    accessor(class, "nodeName", get_node_name, None);
    accessor(class, "tagName", get_tag_name, None);
    accessor(class, "nodeType", get_node_type, None);
    accessor(class, "nodeValue", get_node_value, Some(set_node_value)); // E96-M2, E107-M4
    accessor(class, "parentNode", get_parent, None);
    accessor(class, "parentElement", get_parent_element, None); // E107-M4
    accessor(class, "firstChild", get_first_child, None);
    accessor(class, "lastChild", get_last_child, None);
    accessor(class, "nextSibling", get_next_sibling, None);
    accessor(class, "previousSibling", get_prev_sibling, None);
    accessor(class, "childNodes", get_child_nodes, None);
    accessor(class, "children", get_children, None);
    accessor(class, "id", get_id, Some(set_id));
    accessor(class, "className", get_class_name, Some(set_class_name));
    accessor(
        class,
        "textContent",
        get_text_content,
        Some(set_text_content),
    );
    accessor(class, "style", get_style, Some(set_style));

    // E8-M1: HTML surface + element navigation.
    accessor(class, "innerHTML", get_inner_html, Some(set_inner_html));
    accessor(class, "outerHTML", get_outer_html, Some(set_outer_html));
    accessor(class, "firstElementChild", get_first_element_child, None);
    accessor(class, "lastElementChild", get_last_element_child, None);
    accessor(class, "nextElementSibling", get_next_element_sibling, None);
    accessor(
        class,
        "previousElementSibling",
        get_prev_element_sibling,
        None,
    );
    accessor(class, "childElementCount", get_child_element_count, None);

    // E63-M1: <template>.content (E112-M3: a real fragment).
    accessor(class, "content", get_content, None);

    // E33-M1: Shadow DOM attach + accessor.
    accessor(class, "shadowRoot", get_shadow_root, None);
    method(class, "attachShadow", 1, attach_shadow);
    accessor(class, "host", get_shadow_host, None); // E108-M5: ShadowRoot's
    accessor(class, "mode", get_shadow_mode, None);
    accessor(class, "slotAssignment", get_slot_assignment, None); // E112-M1
    method(class, "assign", 0, assign_slot); // E112-M1
    // E36-M3
    // E33-M2: slot distribution accessors.
    method(class, "assignedNodes", 0, assigned_nodes);
    method(class, "assignedElements", 0, assigned_elements);
    accessor(class, "assignedSlot", get_assigned_slot, None);

    // Methods.
    method(class, "getAttribute", 1, get_attribute);
    method(class, "setAttribute", 2, set_attribute);
    method(class, "removeAttribute", 1, remove_attribute);
    method(class, "hasAttribute", 1, has_attribute);
    method(class, "getAttributeNames", 0, get_attribute_names);
    method(class, "toggleAttribute", 1, toggle_attribute);
    method(class, "appendChild", 1, append_child);
    method(class, "removeChild", 1, remove_child);
    method(class, "insertBefore", 2, insert_before);
    method(class, "replaceChild", 2, replace_child);
    method(class, "cloneNode", 1, clone_node);
    method(class, "setHTMLUnsafe", 1, set_html_unsafe); // E230-M1
    method(class, "insertAdjacentHTML", 2, insert_adjacent_html);
    method(class, "remove", 0, remove_self);
    method(class, "replaceChildren", 0, replace_children); // E107-M4

    // E57-M2: node-relationship queries + adjacent insert.
    method(class, "contains", 1, contains);
    method(class, "compareDocumentPosition", 1, compare_document_position);
    accessor(class, "isConnected", get_is_connected, None);
    method(class, "insertAdjacentElement", 2, insert_adjacent_element);
    method(class, "insertAdjacentText", 2, insert_adjacent_text);

    // E19-M1: modern manipulation + selector matching.
    method(class, "append", 1, append);
    method(class, "prepend", 1, prepend);
    method(class, "before", 1, before);
    method(class, "after", 1, after);
    method(class, "replaceWith", 1, replace_with);
    method(class, "matches", 1, matches);
    method(class, "closest", 1, closest);
    accessor(class, "elements", get_form_elements, None); // E58-M2

    // E58-M3: Constraint Validation API on form controls.
    accessor(class, "validity", get_validity, None);
    accessor(class, "validationMessage", get_validation_message, None);
    accessor(class, "willValidate", get_will_validate, None);
    method(class, "checkValidity", 0, check_validity);
    method(class, "reportValidity", 0, check_validity);
    method(class, "setCustomValidity", 1, set_custom_validity);

    // E19-M2: layout-geometry queries (on-demand layout against the viewport).
    accessor(
        class,
        "offsetWidth",
        super::geometry::get_offset_width,
        None,
    );
    accessor(
        class,
        "offsetHeight",
        super::geometry::get_offset_height,
        None,
    );
    accessor(class, "offsetTop", super::geometry::get_offset_top, None);
    accessor(class, "offsetLeft", super::geometry::get_offset_left, None);
    accessor(
        class,
        "offsetParent",
        super::geometry::get_offset_parent,
        None,
    );
    accessor(
        class,
        "clientWidth",
        super::geometry::get_client_width,
        None,
    );
    accessor(
        class,
        "clientHeight",
        super::geometry::get_client_height,
        None,
    );
    accessor(
        class,
        "scrollWidth",
        super::geometry::get_scroll_width,
        None,
    );
    accessor(
        class,
        "scrollHeight",
        super::geometry::get_scroll_height,
        None,
    );
    // E4-M3: every node (and `document`) is an EventTarget (E107-M4: the
    // methods are inherited from `EventTarget.prototype`).

    // E20-M1: <canvas> 2D context + width/height (meaningful only on <canvas>;
    // the accessors return defaults / no-op on other elements).
    #[cfg(feature = "canvas")] // E104-M5
    method(class, "getContext", 1, super::canvas::get_context);
    // E104-M5: no canvas in this build — `getContext()` is `null`, as for a
    // context type the engine does not have.
    #[cfg(not(feature = "canvas"))]
    method(class, "getContext", 1, |_, _, _| Ok(JsValue::null()));
    accessor(class, "width", get_canvas_width, Some(set_canvas_width));
    accessor(class, "height", get_canvas_height, Some(set_canvas_height));

    // E80-M1: form IDL properties (form controls only; see below).
    accessor(class, "value", get_value, Some(set_value));
    accessor(class, "checked", get_checked, Some(set_checked));
    accessor(class, "disabled", get_disabled, Some(set_disabled));
    accessor(class, "readOnly", get_read_only, Some(set_read_only));
    accessor(class, "type", get_type, Some(set_type));
    accessor(class, "name", get_name, Some(set_name));
    accessor(class, "placeholder", get_placeholder, Some(set_placeholder));

    // E92-M5: URL-reflecting IDL attributes.
    accessor(class, "src", get_src, Some(set_src));
    accessor(class, "href", get_href, Some(set_href));
    accessor(class, "action", get_action, Some(set_action));
    accessor(class, "text", get_script_text, Some(set_script_text)); // E95-M6
}

/// E95-M6: `script.text` is its child text (other elements: `undefined` /
/// an expando).
fn get_script_text(this: &JsValue, _a: &[JsValue], _ctx: &mut Context) -> JsResult<JsValue> {
    match form_tag(this, &["script"])? {
        Some((h, _)) => Ok(js_string!(crate::collect::inline_text(&h.shared.borrow(), h.id)).into()),
        None => Ok(JsValue::undefined()),
    }
}

fn set_script_text(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    match form_tag(this, &["script"])? {
        Some(_) => {
            let text = args.first().unwrap_or(&JsValue::undefined()).to_string(ctx)?;
            set_text_content(this, &[text.into()], ctx)
        }
        None => expando(this, "text", args, ctx),
    }
}

// --- E92-M5: URL-reflecting IDL attributes ---
//
// The getter resolves the attribute against the document base URL ("" when
// absent, the raw value when it does not parse); the setter sets the attribute.
// Other elements get `undefined` / an expando, as for the form properties.

const SRC_TAGS: &[&str] = &[
    "img", "script", "iframe", "frame", "embed", "video", "audio", "source", "track", "input",
];
const HREF_TAGS: &[&str] = &["a", "area", "link", "base"];
const ACTION_TAGS: &[&str] = &["form"];

fn url_attr(
    this: &JsValue,
    tags: &[&'static str],
    attr: &str,
    ctx: &mut Context,
) -> JsResult<JsValue> {
    let Some((h, tag)) = form_tag(this, tags)? else {
        return Ok(JsValue::undefined());
    };
    let raw = h
        .shared
        .borrow()
        .get_attribute(h.id, attr)
        .map(str::to_string);
    let host = ctx.realm().host_defined();
    let Some(state) = host.get::<super::DomState>() else {
        return Ok(JsString::from(raw.unwrap_or_default()).into());
    };
    // E93-M6: `form.action` with no / an empty attribute is the document URL;
    // `base.href` resolves against the document URL, not the base (HTML §4.2.3).
    let doc_url = || state.current_url.borrow().clone();
    let (raw, against) = match (tag, raw.as_deref()) {
        ("form", None | Some("")) => return Ok(JsString::from(doc_url().as_str()).into()),
        // E143-M6: or, in a frame's `about:` document, its creator's.
        ("base", r) => {
            let fallback = state.fallback_base.borrow().clone();
            (r.unwrap_or_default(), fallback.unwrap_or_else(doc_url))
        }
        (_, None) => return Ok(js_string!("").into()),
        (_, Some(r)) => (r, state.document_base()),
    };
    let url = against.join(raw).map(String::from);
    Ok(JsString::from(url.as_deref().unwrap_or(raw)).into())
}

fn get_src(this: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    url_attr(this, SRC_TAGS, "src", ctx)
}

fn set_src(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    form_set_str(this, args, ctx, SRC_TAGS, "src")
}

fn get_href(this: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    url_attr(this, HREF_TAGS, "href", ctx)
}

fn set_href(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    form_set_str(this, args, ctx, HREF_TAGS, "href")
}

fn get_action(this: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    url_attr(this, ACTION_TAGS, "action", ctx)
}

fn set_action(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    form_set_str(this, args, ctx, ACTION_TAGS, "action")
}

// --- E80-M1: form IDL properties ---
//
// Each reflects the DOM state the renderer and the host default actions read
// and write: attributes, and a `<textarea>`'s text children. On an element the
// property does not apply to, the getter yields `undefined` and the setter
// stores a plain own property on the wrapper (what an assignment did before).
//
// E114-M1: `value` and `checked` read and write the control state
// (`starfish_dom::ControlState`), so the attributes stay the defaults.
// E114-M3: `value` by the input's value mode (HTML §4.10.5.4).

const CONTROLS: &[&str] = &["input", "button", "select", "textarea"];
const TEXT_CONTROLS: &[&str] = &["input", "textarea"];
const VALUE_TAGS: &[&str] = &["input", "textarea", "option", "button"];

/// `this` and its tag, when the tag is one of `tags`.
fn form_tag(this: &JsValue, tags: &[&'static str]) -> JsResult<Option<(NodeHandle, &'static str)>> {
    let h = NodeHandle::from_this(this)?;
    let tag = tags
        .iter()
        .copied()
        .find(|t| h.shared.borrow().tag_name(h.id) == Some(t));
    Ok(tag.map(|t| (h, t)))
}

/// The assignment `this[prop] = args[0]` as a plain own property.
fn expando(this: &JsValue, prop: &str, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    if let Some(o) = this.as_object() {
        let v = args.first().cloned().unwrap_or_default();
        o.create_data_property_or_throw(JsString::from(prop), v, ctx)?;
    }
    Ok(JsValue::undefined())
}

/// String attribute reflection (`""` when absent).
fn form_str(this: &JsValue, tags: &[&'static str], attr: &str) -> JsResult<JsValue> {
    if form_tag(this, tags)?.is_none() {
        return Ok(JsValue::undefined());
    }
    attr_value(this, attr)
}

/// Boolean attribute reflection (presence).
fn form_bool(this: &JsValue, tags: &[&'static str], attr: &str) -> JsResult<JsValue> {
    let Some((h, _)) = form_tag(this, tags)? else {
        return Ok(JsValue::undefined());
    };
    let doc = h.shared.borrow();
    Ok(doc.get_attribute(h.id, attr).is_some().into())
}

/// Write `attr` on `h`: `Some(value)` sets it, `None` removes it.
/// E111-M3: a custom element hears of it (`attributeChangedCallback`).
pub(crate) fn write_attr(ctx: &mut Context, h: &NodeHandle, attr: &str, value: Option<&str>) {
    let old = h.shared.borrow().get_attribute(h.id, attr).map(str::to_string);
    match value {
        Some(v) => h.shared.borrow_mut().set_attribute(h.id, attr, v),
        None if old.is_none() => return,
        None => {
            h.shared.borrow_mut().remove_attribute(h.id, attr);
        }
    }
    super::observer::record_attribute(ctx, h.id, attr);
    super::custom_elements::react_attribute_changed(ctx, h.id, attr, old, value.map(str::to_string));
}

fn form_set_str(
    this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
    tags: &[&'static str],
    prop: &str,
) -> JsResult<JsValue> {
    let Some((h, _)) = form_tag(this, tags)? else {
        return expando(this, prop, args, ctx);
    };
    let v = arg_str(args, 0, ctx)?;
    write_attr(ctx, &h, prop, Some(&v));
    Ok(JsValue::undefined())
}

fn form_set_bool(
    this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
    tags: &[&'static str],
    prop: &str,
) -> JsResult<JsValue> {
    let Some((h, _)) = form_tag(this, tags)? else {
        return expando(this, prop, args, ctx);
    };
    let on = args.first().is_some_and(JsValue::to_boolean);
    write_attr(ctx, &h, &prop.to_ascii_lowercase(), on.then_some(""));
    Ok(JsValue::undefined())
}

fn get_value(this: &JsValue, _a: &[JsValue], _ctx: &mut Context) -> JsResult<JsValue> {
    let Some((h, tag)) = form_tag(this, VALUE_TAGS)? else {
        return Ok(JsValue::undefined());
    };
    let doc = h.shared.borrow();
    let attr = doc.get_attribute(h.id, "value");
    let s = match (tag, doc.value_mode(h.id)) {
        // E114-M3: the API value, its line breaks normalized.
        ("textarea", _) => doc
            .control_value(h.id)
            .replace("\r\n", "\n")
            .replace('\r', "\n"),
        (_, Some("value")) => doc.api_value(h.id), // E196-M1
        (_, Some("default/on")) => attr.unwrap_or("on").to_string(),
        // shortcut: no file is ever chosen, so no `C:\fakepath\` name; when
        // the engine gets a file picker.
        (_, Some("filename")) => String::new(),
        ("option", _) => doc.option_value(h.id),
        _ => attr.unwrap_or("").to_string(),
    };
    Ok(JsString::from(s).into())
}

fn set_value(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let Some((h, tag)) = form_tag(this, VALUE_TAGS)? else {
        return expando(this, "value", args, ctx);
    };
    // `null` → "" (the IDL's LegacyNullToEmptyString).
    let v = match args.first() {
        Some(v) if v.is_null() => String::new(),
        _ => arg_str(args, 0, ctx)?,
    };
    let mode = h.shared.borrow().value_mode(h.id);
    match (tag, mode) {
        ("textarea", _) | (_, Some("value")) => h.shared.borrow_mut().set_sanitized_value(h.id, &v),
        // E114-M3: only "" (no file chosen) may be set.
        (_, Some("filename")) if !v.is_empty() => {
            let msg = "This input element accepts a filename, which may only be programmatically set to the empty string.";
            return Err(super::interfaces::dom_err(ctx, "InvalidStateError", msg));
        }
        (_, Some("filename")) => {}
        _ => write_attr(ctx, &h, "value", Some(&v)),
    }
    Ok(JsValue::undefined())
}

fn get_checked(this: &JsValue, _a: &[JsValue], _ctx: &mut Context) -> JsResult<JsValue> {
    let Some((h, _)) = form_tag(this, &["input"])? else {
        return Ok(JsValue::undefined());
    };
    let on = h.shared.borrow().checkedness(h.id);
    Ok(on.into())
}

fn set_checked(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let Some((h, _)) = form_tag(this, &["input"])? else {
        return expando(this, "checked", args, ctx);
    };
    let on = args.first().is_some_and(JsValue::to_boolean);
    h.shared.borrow_mut().set_checkedness(h.id, on);
    Ok(JsValue::undefined())
}

fn get_disabled(this: &JsValue, _a: &[JsValue], _ctx: &mut Context) -> JsResult<JsValue> {
    form_bool(this, CONTROLS, "disabled")
}

fn set_disabled(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    form_set_bool(this, args, ctx, CONTROLS, "disabled")
}

fn get_read_only(this: &JsValue, _a: &[JsValue], _ctx: &mut Context) -> JsResult<JsValue> {
    form_bool(this, TEXT_CONTROLS, "readonly")
}

fn set_read_only(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    form_set_bool(this, args, ctx, TEXT_CONTROLS, "readOnly")
}

/// `input.type` (default "text") / `button.type` (default "submit"), lowercased.
fn get_type(this: &JsValue, _a: &[JsValue], _ctx: &mut Context) -> JsResult<JsValue> {
    let Some((h, tag)) = form_tag(this, &["input", "button", "script"])? else {
        return Ok(JsValue::undefined());
    };
    let doc = h.shared.borrow();
    // E95-M6: `script.type` reflects too (no default), as it is written.
    let ty = match tag {
        "input" => doc.input_kind(h.id).unwrap_or("text"),
        "button" => doc.button_kind(h.id).unwrap_or("submit"),
        _ => doc.get_attribute(h.id, "type").unwrap_or(""),
    };
    Ok(JsString::from(ty).into())
}

fn set_type(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    form_set_str(this, args, ctx, &["input", "button", "script"], "type")
}

fn get_name(this: &JsValue, _a: &[JsValue], _ctx: &mut Context) -> JsResult<JsValue> {
    // E91-M5: `doctype.name`.
    let h = NodeHandle::from_this(this)?;
    if let NodeKind::Doctype(d) = h.shared.borrow().kind(h.id) {
        return Ok(JsString::from(d.name.as_str()).into());
    }
    form_str(this, CONTROLS, "name")
}

fn set_name(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    form_set_str(this, args, ctx, CONTROLS, "name")
}

fn get_placeholder(this: &JsValue, _a: &[JsValue], _ctx: &mut Context) -> JsResult<JsValue> {
    form_str(this, TEXT_CONTROLS, "placeholder")
}

fn set_placeholder(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    form_set_str(this, args, ctx, TEXT_CONTROLS, "placeholder")
}

// --- E20-M1: <canvas> width/height (attr-backed, default 300×150) ---

/// Parse a canvas dimension attribute (`width`/`height`) to a non-negative
/// integer, falling back to the spec default.
fn canvas_dim(doc: &Document, id: NodeId, attr: &str, default: f64) -> f64 {
    doc.get_attribute(id, attr)
        .and_then(|s| s.trim().parse::<f64>().ok())
        .filter(|n| n.is_finite() && *n >= 0.0)
        .unwrap_or(default)
}

fn get_canvas_width(this: &JsValue, _a: &[JsValue], _ctx: &mut Context) -> JsResult<JsValue> {
    let h = NodeHandle::from_this(this)?;
    let doc = h.shared.borrow();
    if doc.tag_name(h.id) != Some("canvas") {
        return Ok(JsValue::undefined());
    }
    Ok(JsValue::from(canvas_dim(&doc, h.id, "width", 300.0)))
}

fn get_canvas_height(this: &JsValue, _a: &[JsValue], _ctx: &mut Context) -> JsResult<JsValue> {
    let h = NodeHandle::from_this(this)?;
    let doc = h.shared.borrow();
    if doc.tag_name(h.id) != Some("canvas") {
        return Ok(JsValue::undefined());
    }
    Ok(JsValue::from(canvas_dim(&doc, h.id, "height", 150.0)))
}

/// Set a canvas dimension: write the attribute and reset the op list (per spec,
/// changing a canvas dimension clears its bitmap). No-op off `<canvas>`.
fn set_canvas_dim(this: &JsValue, args: &[JsValue], ctx: &mut Context, attr: &str) -> JsResult<()> {
    let h = NodeHandle::from_this(this)?;
    {
        let doc = h.shared.borrow();
        if doc.tag_name(h.id) != Some("canvas") {
            return Ok(());
        }
    }
    let n = match args.first() {
        Some(v) => v.to_number(ctx)?,
        None => return Ok(()),
    };
    if !n.is_finite() || n < 0.0 {
        return Ok(());
    }
    let mut doc = h.shared.borrow_mut();
    doc.set_attribute(h.id, attr, &(n as u32).to_string());
    doc.canvas_reset(h.id);
    Ok(())
}

fn set_canvas_width(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    set_canvas_dim(this, args, ctx, "width")?;
    Ok(JsValue::undefined())
}

fn set_canvas_height(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    set_canvas_dim(this, args, ctx, "height")?;
    Ok(JsValue::undefined())
}

// --- small helpers shared with document.rs ---

/// String arg coerced to a Rust `String` (missing arg → "").
pub(crate) fn arg_str(args: &[JsValue], i: usize, ctx: &mut Context) -> JsResult<String> {
    match args.get(i) {
        Some(v) => Ok(v.to_string(ctx)?.to_std_string_escaped()),
        None => Ok(String::new()),
    }
}

/// Downcast a value (an argument) to a `NodeHandle`, throwing if it is not a node.
/// The node to put in a tree.
fn arg_child(args: &[JsValue], i: usize, ctx: &mut Context) -> JsResult<NodeHandle> {
    refuse_attr(args, i, ctx)?;
    arg_node(args, i)
}

/// E232-M1: an `Attr`, which is a node with no handle, goes nowhere in a tree.
fn refuse_attr(args: &[JsValue], i: usize, ctx: &mut Context) -> JsResult<()> {
    let object = args.get(i).and_then(JsValue::as_object).filter(|o| !o.is::<NodeHandle>());
    match object.map(|o| o.get(js_string!("__sf_name"), ctx)).transpose()? {
        Some(name) if name.is_string() => {
            Err(super::interfaces::dom_err(ctx, "HierarchyRequestError", "An attribute has no place among the children."))
        }
        _ => Ok(()),
    }
}

pub(crate) fn arg_node(args: &[JsValue], i: usize) -> JsResult<NodeHandle> {
    args.get(i)
        .and_then(|v| v.as_object())
        .and_then(|o| o.downcast_ref::<NodeHandle>().map(|h| h.clone()))
        .ok_or_else(|| {
            JsNativeError::typ()
                .with_message("argument is not a DOM node")
                .into()
        })
}

/// Concatenate all descendant Text payloads of `id` in document order.
pub(crate) fn text_content(doc: &Document, id: NodeId) -> String {
    let mut out = String::new();
    collect_text(doc, id, &mut out);
    out
}

fn collect_text(doc: &Document, id: NodeId, out: &mut String) {
    match doc.kind(id) {
        NodeKind::Text(t) => out.push_str(t),
        _ => {
            for c in doc.children(id) {
                collect_text(doc, c, out);
            }
        }
    }
}

/// Is `maybe_ancestor` an ancestor of (or equal to) `node`?
fn is_ancestor_or_self(doc: &Document, maybe_ancestor: NodeId, node: NodeId) -> bool {
    let mut cur = Some(node);
    while let Some(n) = cur {
        if n == maybe_ancestor {
            return true;
        }
        cur = doc.parent(n);
    }
    false
}

// --- read accessors ---

/// E107-M4: an element's `tagName`: the qualified name, uppercased for HTML
/// elements only.
fn element_tag_name(ctx: &Context, h: &NodeHandle) -> Option<String> {
    let name = h.shared.borrow().tag_name(h.id)?.to_string();
    let (ns, _, _) = super::members::element_names(ctx, h);
    Some(if ns == super::interfaces::XHTML_NS && !in_xml(ctx, h) {
        name.to_ascii_uppercase()
    } else {
        name
    })
}

fn get_node_name(this: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let h = NodeHandle::from_this(this)?;
    if let Some(t) = element_tag_name(ctx, &h) {
        return Ok(JsString::from(t).into());
    }
    let doc = h.shared.borrow();
    let s = match doc.kind(h.id) {
        NodeKind::Document => "#document".to_string(),
        NodeKind::Doctype(d) => d.name.clone(),
        NodeKind::Element(e) => e.name.to_ascii_uppercase(),
        NodeKind::Text(_) if super::is_cdata(ctx, &h.shared, h.id) => "#cdata-section".to_string(),
        NodeKind::Text(_) => "#text".to_string(),
        NodeKind::Comment(_) => "#comment".to_string(),
        NodeKind::ProcessingInstruction(t, _) => t.clone(), // E110-M1
        NodeKind::ShadowRoot(_) | NodeKind::DocumentFragment => "#document-fragment".to_string(), // E63-M2
    };
    Ok(JsString::from(s).into())
}

fn get_tag_name(this: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let h = NodeHandle::from_this(this)?;
    match element_tag_name(ctx, &h) {
        Some(t) => Ok(JsString::from(t).into()),
        None => Ok(JsValue::null()),
    }
}

/// E107-M4: `nodeValue = v` on a text / comment node sets its data (`null`
/// → ""); a no-op elsewhere.
fn set_node_value(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let h = NodeHandle::from_this(this)?;
    if matches!(
        h.shared.borrow().kind(h.id),
        NodeKind::Text(_) | NodeKind::Comment(_) | NodeKind::ProcessingInstruction(..)
    ) {
        let s = match args.first() {
            Some(v) if v.is_null() => String::new(),
            _ => arg_str(args, 0, ctx)?,
        };
        super::members::write_data(ctx, &h, &s);
    }
    Ok(JsValue::undefined())
}

/// E96-M2: `node.nodeValue` — a text / comment node's data, else null.
fn get_node_value(this: &JsValue, _a: &[JsValue], _ctx: &mut Context) -> JsResult<JsValue> {
    let h = NodeHandle::from_this(this)?;
    let doc = h.shared.borrow();
    Ok(match doc.kind(h.id) {
        NodeKind::Text(t) | NodeKind::Comment(t) | NodeKind::ProcessingInstruction(_, t) => JsString::from(t.as_str()).into(),
        _ => JsValue::null(),
    })
}

fn get_node_type(this: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let h = NodeHandle::from_this(this)?;
    let doc = h.shared.borrow();
    let n = match doc.kind(h.id) {
        NodeKind::Element(_) => 1,
        NodeKind::Text(_) if super::is_cdata(ctx, &h.shared, h.id) => 4,
        NodeKind::Text(_) => 3,
        NodeKind::Comment(_) => 8,
        NodeKind::ProcessingInstruction(..) => 7, // E110-M1
        NodeKind::Doctype(_) => 10,
        NodeKind::Document => 9,
        NodeKind::ShadowRoot(_) => 11, // E33-M1: DocumentFragment node type
        NodeKind::DocumentFragment => 11, // E63-M2
    };
    Ok(JsValue::from(n))
}

fn get_parent(this: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let h = NodeHandle::from_this(this)?;
    let id = {
        let doc = h.shared.borrow();
        // E107-M4: a shadow root's arena parent is its host, but it has none.
        match doc.kind(h.id) {
            NodeKind::ShadowRoot(_) => None,
            _ => doc.parent(h.id),
        }
    };
    wrap_opt(id, ctx)
}

/// E107-M4: the parent if it is an element.
fn get_parent_element(this: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let h = NodeHandle::from_this(this)?;
    let id = {
        let doc = h.shared.borrow();
        match doc.kind(h.id) {
            NodeKind::ShadowRoot(_) => None,
            _ => doc.parent(h.id).filter(|&p| doc.tag_name(p).is_some()),
        }
    };
    wrap_opt(id, ctx)
}

fn get_first_child(this: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let h = NodeHandle::from_this(this)?;
    let id = h.shared.borrow().first_child(h.id);
    wrap_opt(id, ctx)
}

fn get_last_child(this: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let h = NodeHandle::from_this(this)?;
    let id = h.shared.borrow().last_child(h.id);
    wrap_opt(id, ctx)
}

fn get_next_sibling(this: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let h = NodeHandle::from_this(this)?;
    let id = h.shared.borrow().next_sibling(h.id);
    wrap_opt(id, ctx)
}

fn get_prev_sibling(this: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let h = NodeHandle::from_this(this)?;
    let id = h.shared.borrow().prev_sibling(h.id);
    wrap_opt(id, ctx)
}

fn get_child_nodes(this: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    super::live::children(this, false, ctx)
}

fn get_children(this: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    super::live::children(this, true, ctx)
}

/// Wrap each id and collect into a static JS `Array` of wrappers.
pub(crate) fn nodes_to_array(ids: &[NodeId], ctx: &mut Context) -> JsResult<JsValue> {
    let mut items: Vec<JsValue> = Vec::with_capacity(ids.len());
    for &id in ids {
        items.push(wrap_node(id, ctx)?.into());
    }
    Ok(JsArray::from_iter(items, ctx).into())
}

fn get_id(this: &JsValue, _a: &[JsValue], _ctx: &mut Context) -> JsResult<JsValue> {
    attr_value(this, "id")
}

fn set_id(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let h = NodeHandle::from_this(this)?;
    let v = arg_str(args, 0, ctx)?;
    write_attr(ctx, &h, "id", Some(&v));
    Ok(JsValue::undefined())
}

fn get_class_name(this: &JsValue, _a: &[JsValue], _ctx: &mut Context) -> JsResult<JsValue> {
    attr_value(this, "class")
}

fn set_class_name(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let h = NodeHandle::from_this(this)?;
    let v = arg_str(args, 0, ctx)?;
    write_attr(ctx, &h, "class", Some(&v));
    Ok(JsValue::undefined())
}

/// Attribute value (or "" when absent/non-element), as a JS string. `id`/
/// `className` reflect the empty string when absent (per the IDL).
fn attr_value(this: &JsValue, name: &str) -> JsResult<JsValue> {
    let h = NodeHandle::from_this(this)?;
    let doc = h.shared.borrow();
    let s = doc.get_attribute(h.id, name).unwrap_or("").to_string();
    Ok(JsString::from(s).into())
}

fn get_text_content(this: &JsValue, _a: &[JsValue], _ctx: &mut Context) -> JsResult<JsValue> {
    let h = NodeHandle::from_this(this)?;
    let doc = h.shared.borrow();
    // E107-M4: data for text / comment, null for document / doctype.
    Ok(match doc.kind(h.id) {
        NodeKind::Comment(t) | NodeKind::ProcessingInstruction(_, t) => JsString::from(t.as_str()).into(),
        NodeKind::Document | NodeKind::Doctype(_) => JsValue::null(),
        _ => JsString::from(text_content(&doc, h.id)).into(),
    })
}

fn set_text_content(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let h = NodeHandle::from_this(this)?;
    // E107-M4: `null` → "" (LegacyNullToEmptyString); text / comment set their
    // data; document / doctype ignore it. E123-M3: `undefined` is null too.
    let s = match args.first() {
        Some(v) if v.is_null_or_undefined() => String::new(),
        _ => arg_str(args, 0, ctx)?,
    };
    let kind = h.shared.borrow().kind(h.id).clone();
    match kind {
        NodeKind::Text(_) | NodeKind::Comment(_) | NodeKind::ProcessingInstruction(..) => {
            super::members::write_data(ctx, &h, &s);
            return Ok(JsValue::undefined());
        }
        NodeKind::Document | NodeKind::Doctype(_) => return Ok(JsValue::undefined()),
        _ => {}
    }
    let (removed, added) = {
        let mut doc = h.shared.borrow_mut();
        // Remove all children, then append a single Text node when non-empty.
        let removed = doc.children(h.id);
        for c in &removed {
            doc.detach(*c);
        }
        let mut added = Vec::new();
        if !s.is_empty() {
            let t = doc.create_text(&s);
            doc.append_child(h.id, t);
            added.push(t);
        }
        (removed, added)
    };
    record_inserted(ctx, h.id, added, removed);
    Ok(JsValue::undefined())
}

/// E108-M4: `el.style = text` sets `el.style.cssText` (`[PutForwards]`).
fn set_style(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let style = get_style(this, &[], ctx)?;
    if let Some(style) = style.as_object() {
        let text = args.first().cloned().unwrap_or_default();
        style.set(js_string!("cssText"), text, true, ctx)?;
    }
    Ok(JsValue::undefined())
}

fn get_style(this: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let h = NodeHandle::from_this(this)?;
    super::style::style_object(h, ctx)
}

// --- attribute methods ---

/// E108-M1: the attribute name argument: lowercased on HTML elements, as given
/// on others (`viewBox`).
fn attr_name(h: &NodeHandle, args: &[JsValue], ctx: &mut Context) -> JsResult<String> {
    let name = arg_str(args, 0, ctx)?;
    // (E232-M1: and only in a document of HTML.)
    let in_xml = |s: &super::DomState| super::interfaces::xml_type(s, &h.shared.borrow(), h.id).is_some();
    let html = !name.bytes().any(|b| b.is_ascii_uppercase())
        || super::members::element_names(ctx, h).0 == super::interfaces::XHTML_NS
            && crate::frames::with_owner(ctx, &h.shared, in_xml) != Some(true);
    Ok(if html { name.to_ascii_lowercase() } else { name })
}

/// E157-M3: `attr_name`, checked, of an attribute that may be made.
fn new_attr_name(h: &NodeHandle, args: &[JsValue], ctx: &mut Context) -> JsResult<String> {
    let name = attr_name(h, args, ctx)?;
    if !super::members::is_attribute_name(&name) {
        let message = "The name is not a valid attribute name.";
        return Err(super::interfaces::dom_err(ctx, "InvalidCharacterError", message));
    }
    Ok(name)
}

fn get_attribute(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let h = NodeHandle::from_this(this)?;
    let name = attr_name(&h, args, ctx)?;
    let doc = h.shared.borrow();
    match doc.get_attribute(h.id, &name) {
        Some(v) => Ok(JsString::from(v).into()),
        None => Ok(JsValue::null()),
    }
}

fn set_attribute(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let h = NodeHandle::from_this(this)?;
    let name = new_attr_name(&h, args, ctx)?;
    let value = arg_str(args, 1, ctx)?;
    // E57-M1: capture old value before mutating for attributeChangedCallback.
    let old = h.shared.borrow().get_attribute(h.id, &name).map(str::to_owned);
    h.shared.borrow_mut().set_attribute_raw(h.id, &name, &value);
    if old.is_none() {
        super::members::note_attr_without_ns(ctx, h.id, &name); // E157-M3
        super::handler::attribute_added(&h, &name, ctx); // E108-M2
    }
    super::observer::record_attribute(ctx, h.id, &name);
    super::custom_elements::react_attribute_changed(ctx, h.id, &name, old, Some(value)); // E57-M1
    Ok(JsValue::undefined())
}

fn remove_attribute(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let h = NodeHandle::from_this(this)?;
    let name = attr_name(&h, args, ctx)?;
    // E57-M1: capture old value before mutating for attributeChangedCallback.
    let old = h.shared.borrow().get_attribute(h.id, &name).map(str::to_owned);
    h.shared.borrow_mut().remove_attribute_raw(h.id, &name);
    if old.is_some() {
        super::observer::record_attribute(ctx, h.id, &name); // E109-M2: none when absent
    }
    super::custom_elements::react_attribute_changed(ctx, h.id, &name, old, None); // E57-M1
    Ok(JsValue::undefined())
}

fn has_attribute(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let h = NodeHandle::from_this(this)?;
    let name = attr_name(&h, args, ctx)?;
    let doc = h.shared.borrow();
    Ok(JsValue::from(doc.get_attribute(h.id, &name).is_some()))
}

fn get_attribute_names(this: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let h = NodeHandle::from_this(this)?;
    let names = h.shared.borrow().attribute_names(h.id);
    let items: Vec<JsValue> = names
        .into_iter()
        .map(|n| JsString::from(n).into())
        .collect();
    Ok(JsArray::from_iter(items, ctx).into())
}

fn toggle_attribute(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let h = NodeHandle::from_this(this)?;
    let name = new_attr_name(&h, args, ctx)?;
    let force = args.get(1).map(|v| v.to_boolean());
    let changed;
    let add;
    let old = h.shared.borrow().get_attribute(h.id, &name).map(str::to_string);
    {
        let mut doc = h.shared.borrow_mut();
        let present = old.is_some();
        add = force.unwrap_or(!present);
        if add && !present {
            doc.set_attribute_raw(h.id, &name, "");
            changed = true;
        } else if !add && present {
            doc.remove_attribute_raw(h.id, &name);
            changed = true;
        } else {
            changed = false;
        }
    }
    if changed {
        super::observer::record_attribute(ctx, h.id, &name);
        let new = add.then(String::new);
        super::custom_elements::react_attribute_changed(ctx, h.id, &name, old, new); // E111-M3
    }
    Ok(JsValue::from(add))
}

// --- tree mutation methods ---

/// E95-M6: record a DOM-API insertion's childList mutation, then run the
/// `<script>`s it connected (fragment parsing calls `record_childlist` only).
fn record_inserted(ctx: &mut Context, parent: NodeId, added: Vec<NodeId>, removed: Vec<NodeId>) {
    super::observer::record_childlist(ctx, parent, added.clone(), removed);
    super::script::inserted(ctx, parent, &added);
}

/// E107-M4: DOM "ensure pre-insertion validity" (`replacing`: the "replace"
/// variant, where `child` leaves). Returns the `DOMException` name to throw.
fn pre_insert_error(
    doc: &Document,
    parent: NodeId,
    node: NodeId,
    child: Option<NodeId>,
    replacing: bool,
) -> Option<&'static str> {
    use NodeKind as K;
    const HIER: Option<&str> = Some("HierarchyRequestError");
    if !matches!(
        doc.kind(parent),
        K::Document | K::DocumentFragment | K::ShadowRoot(_) | K::Element(_)
    ) {
        return HIER;
    }
    if is_ancestor_or_self(doc, node, parent) {
        return HIER;
    }
    if child.is_some_and(|c| doc.parent(c) != Some(parent)) {
        return Some("NotFoundError");
    }
    let parent_is_doc = matches!(doc.kind(parent), K::Document);
    match doc.kind(node) {
        K::Document | K::ShadowRoot(_) => return HIER,
        K::Text(_) if parent_is_doc => return HIER,
        K::Doctype(_) if !parent_is_doc => return HIER,
        _ => {}
    }
    if !parent_is_doc {
        return None;
    }
    let kids = doc.children(parent);
    let others = |f: &dyn Fn(NodeId) -> bool| {
        kids.iter()
            .any(|&k| Some(k) != child.filter(|_| replacing) && f(k))
    };
    let is_el = |k: NodeId| doc.tag_name(k).is_some();
    let is_dt = |k: NodeId| matches!(doc.kind(k), K::Doctype(_));
    let pos = child.and_then(|c| kids.iter().position(|&k| k == c));
    let doctype_after = pos.is_some_and(|i| kids[i + 1..].iter().any(|&k| is_dt(k)));
    let element_before = pos.is_some_and(|i| kids[..i].iter().any(|&k| is_el(k)));
    let element_ok = |n_el: usize| {
        n_el == 0
            || n_el == 1
                && !others(&is_el)
                && (!child.is_some_and(is_dt) || replacing)
                && !doctype_after
    };
    let bad = match doc.kind(node) {
        K::DocumentFragment => {
            let fk = doc.children(node);
            let n_el = fk.iter().filter(|&&k| is_el(k)).count();
            fk.iter().any(|&k| matches!(doc.kind(k), K::Text(_))) || n_el > 1 || !element_ok(n_el)
        }
        K::Element(_) => !element_ok(1),
        K::Doctype(_) => {
            others(&is_dt) || element_before || (child.is_none() && kids.iter().any(|&k| is_el(k)))
        }
        _ => false,
    };
    if bad {
        HIER
    } else {
        None
    }
}

fn hierarchy_check(
    ctx: &mut Context,
    doc: &Document,
    parent: NodeId,
    node: NodeId,
    child: Option<NodeId>,
    replacing: bool,
) -> JsResult<()> {
    match pre_insert_error(doc, parent, node, child, replacing) {
        Some(name) => Err(super::interfaces::dom_err(
            ctx,
            name,
            "The operation would yield an incorrect node tree.",
        )),
        None => Ok(()),
    }
}

fn append_child(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let h = NodeHandle::from_this(this)?;
    crate::frames::adopt(ctx, args.first())?; // E99-M3
    let child = arg_child(args, 0, ctx)?;
    hierarchy_check(ctx, &h.shared.borrow(), h.id, child.id, None, false)?; // E107-M4
    let added = {
        let mut doc = h.shared.borrow_mut();
        // E63-M2: a DocumentFragment argument moves its children, not itself.
        append_flattening(&mut doc, h.id, child.id)
    };
    if !added.is_empty() {
        record_inserted(ctx, h.id, added, Vec::new());
    }
    // Return the appended child (the same cached wrapper).
    Ok(args[0].clone())
}

// --- E33-M1: Shadow DOM ---

/// E108-M5: `shadowRoot.host`: its arena parent.
fn get_shadow_host(this: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let h = NodeHandle::from_this(this)?;
    let host = {
        let doc = h.shared.borrow();
        doc.shadow_mode(h.id).and_then(|_| doc.parent(h.id))
    };
    wrap_opt(host, ctx)
}

/// E112-M1: `shadowRoot.slotAssignment`.
fn get_slot_assignment(this: &JsValue, _a: &[JsValue], _ctx: &mut Context) -> JsResult<JsValue> {
    let h = NodeHandle::from_this(this)?;
    let doc = h.shared.borrow();
    if doc.shadow_mode(h.id).is_none() {
        return Ok(JsValue::undefined());
    }
    Ok(js_string!(if doc.is_manual_slot_assignment(h.id) { "manual" } else { "named" }).into())
}

/// E112-M1: `slot.assign(...nodes)`: each an element or a text node.
fn assign_slot(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let h = NodeHandle::from_this(this)?;
    let mut nodes = Vec::new();
    for a in args {
        let n = NodeHandle::from_this(a).ok().filter(|n| {
            matches!(n.shared.borrow().kind(n.id), NodeKind::Element(_) | NodeKind::Text(_))
        });
        let Some(n) = n else {
            return Err(super::type_err("Failed to execute 'assign': the argument is not an Element or a Text"));
        };
        nodes.push(n.id);
    }
    h.shared.borrow_mut().assign_slot(h.id, &nodes);
    super::observer::slots_changed(ctx, None, None); // a node may leave another tree's slot
    Ok(JsValue::undefined())
}

/// E108-M5: `shadowRoot.mode`.
fn get_shadow_mode(this: &JsValue, _a: &[JsValue], _ctx: &mut Context) -> JsResult<JsValue> {
    let h = NodeHandle::from_this(this)?;
    let mode = h.shared.borrow().shadow_mode(h.id);
    Ok(mode.map_or(JsValue::undefined(), |m| {
        js_string!(if m == ShadowMode::Closed { "closed" } else { "open" }).into()
    }))
}

/// `element.attachShadow({ mode, … })` → the shadow root (wrapped).
fn attach_shadow(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let h = NodeHandle::from_this(this)?;
    let init = args.first().and_then(|v| v.as_object());
    let mode = match &init {
        Some(o) => o.get(js_string!("mode"), ctx)?.to_string(ctx)?.to_std_string_escaped(),
        None => String::new(),
    };
    let mode = match mode.as_str() {
        "closed" => ShadowMode::Closed,
        "open" => ShadowMode::Open,
        _ => return Err(super::type_err("Failed to execute 'attachShadow': the mode is neither 'open' nor 'closed'")),
    };
    let mut flag = |name: JsString| match &init {
        Some(o) => Ok::<_, boa_engine::JsError>(o.get(name, ctx)?.to_boolean()),
        None => Ok(false),
    };
    let flags = ShadowFlags {
        clonable: flag(js_string!("clonable"))?,
        serializable: flag(js_string!("serializable"))?,
        declarative: false,
    };
    let delegates = flag(js_string!("delegatesFocus"))?;
    // E112-M1: `slotAssignment: "named" | "manual"`.
    let manual = match &init {
        Some(o) => match o.get(js_string!("slotAssignment"), ctx)? {
            v if v.is_undefined() => false,
            v => match v.to_string(ctx)?.to_std_string_escaped().as_str() {
                "named" => false,
                "manual" => true,
                _ => return Err(super::type_err("Failed to execute 'attachShadow': invalid slotAssignment")),
            },
        },
        None => false,
    };
    // E230-M1: who can have one, and who has one (DOM "attach a shadow root").
    let (fits, old) = {
        let doc = h.shared.borrow();
        let html = !doc.has_own_namespace(h.id) || doc.namespace(h.id) == "http://www.w3.org/1999/xhtml";
        (html && doc.tag_name(h.id).is_some_and(starfish_dom::is_shadow_host_name), doc.shadow_root(h.id))
    };
    if !fits {
        return Err(super::interfaces::dom_err(ctx, "NotSupportedError", "This element does not support attachShadow"));
    }
    if let Some(root) = old {
        // That of the parser is handed over once, empty.
        let (kept, was) = {
            let doc = h.shared.borrow();
            (doc.shadow_flags(root), doc.shadow_mode(root))
        };
        if !kept.declarative || was != Some(mode) {
            let message = "Shadow root cannot be created on a host which already hosts a shadow tree.";
            return Err(super::interfaces::dom_err(ctx, "NotSupportedError", message));
        }
        let removed = {
            let mut doc = h.shared.borrow_mut();
            doc.set_shadow_flags(root, ShadowFlags { declarative: false, ..kept });
            let removed = doc.children(root);
            removed.iter().for_each(|&c| doc.detach(c));
            removed
        };
        super::observer::record_childlist(ctx, root, Vec::new(), removed);
        return Ok(wrap_node(root, ctx)?.into());
    }
    let sr = {
        let mut doc = h.shared.borrow_mut();
        let sr = doc.attach_shadow(h.id, mode);
        doc.set_shadow_flags(sr, flags);
        if manual {
            doc.set_manual_slot_assignment(sr);
        }
        if delegates {
            doc.set_delegates_focus(h.id); // E194-M1
        }
        sr
    };
    super::observer::slots_changed(ctx, Some(&[h.id]), None);
    Ok(wrap_node(sr, ctx)?.into())
}

/// E63-M1, E112-M3: `template.content` → its content DocumentFragment (what
/// the parser put in it). For non-`<template>` elements, `.content` is `null`.
fn get_content(this: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let h = NodeHandle::from_this(this)?;
    let is_template = h
        .shared
        .borrow()
        .tag_name(h.id)
        .is_some_and(|t| t.eq_ignore_ascii_case("template"));
    if is_template {
        let content = h.shared.borrow_mut().template_content(h.id); // E112-M3
        Ok(wrap_node(content, ctx)?.into())
    } else {
        Ok(JsValue::null())
    }
}

/// `element.shadowRoot` → the shadow root (wrapped) iff it exists AND is open;
/// otherwise `null` (closed roots are not exposed here).
fn get_shadow_root(this: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let h = NodeHandle::from_this(this)?;
    let open_root = {
        let doc = h.shared.borrow();
        doc.shadow_root(h.id)
            .filter(|&sr| doc.shadow_mode(sr) == Some(ShadowMode::Open))
    };
    match open_root {
        Some(sr) => Ok(wrap_node(sr, ctx)?.into()),
        None => Ok(JsValue::null()),
    }
}

/// E33-M2: `slot.assignedNodes()` → the distributed light-DOM nodes (the
/// optional `{flatten}` arg is ignored for MVP). Empty array for a non-slot.
fn assigned_nodes(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let h = NodeHandle::from_this(this)?;
    let flatten = flatten_arg(args, ctx)?;
    let ids = slotted(&h, flatten);
    nodes_to_array(&ids, ctx)
}

/// E112-M1: the `{ flatten }` option of `assignedNodes` / `assignedElements`.
fn flatten_arg(args: &[JsValue], ctx: &mut Context) -> JsResult<bool> {
    match args.first().and_then(|v| v.as_object()) {
        Some(o) => Ok(o.get(js_string!("flatten"), ctx)?.to_boolean()),
        None => Ok(false),
    }
}

/// The nodes assigned to slot `h` (flattened: through nested slots, with
/// fallback content).
fn slotted(h: &NodeHandle, flatten: bool) -> Vec<NodeId> {
    let doc = h.shared.borrow();
    match (doc.tag_name(h.id) == Some("slot"), flatten) {
        (false, _) => Vec::new(),
        (true, true) => doc.slot_flattened_nodes(h.id),
        (true, false) => doc.slot_assigned_nodes(h.id),
    }
}

/// E33-M2: `slot.assignedElements()` → as `assignedNodes` but only elements.
fn assigned_elements(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let h = NodeHandle::from_this(this)?;
    let flatten = flatten_arg(args, ctx)?;
    let mut ids = slotted(&h, flatten);
    ids.retain(|&id| h.shared.borrow().tag_name(id).is_some());
    nodes_to_array(&ids, ctx)
}

/// E58-M2: `form.elements` → an array of the form's descendant form controls
/// (`input`/`select`/`textarea`/`button`) in document order. Empty unless `this`
/// is a `<form>`.
fn get_form_elements(this: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let h = NodeHandle::from_this(this)?;
    let ids: Vec<NodeId> = {
        let doc = h.shared.borrow();
        match doc.tag_name(h.id) {
            Some("form") => doc.form_controls(h.id),
            _ => Vec::new(),
        }
    };
    nodes_to_array(&ids, ctx)
}

// E58-M3: Constraint Validation API. The built-in validity flags come from the
// shared `starfish_style::validity` helper (the single source of truth, also
// used by `:valid`/`:invalid`); the custom error lives in a `DomState` side
// table keyed by `NodeId.index()`.

/// Read the custom validity message for `id` from the `DomState` side table.
fn custom_validity_msg(ctx: &mut Context, id: NodeId) -> String {
    ctx.realm()
        .host_defined()
        .get::<super::DomState>()
        .and_then(|s| s.custom_validity.borrow().get(&id.index()).cloned())
        .unwrap_or_default()
}

/// `el.validity` → a ValidityState plain object with the per-flag booleans.
fn get_validity(this: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let h = NodeHandle::from_this(this)?;
    let v = starfish_style::validity(&h.shared.borrow(), h.id);
    let mut init = ObjectInitializer::new(ctx);
    for (name, flag) in [
        ("valueMissing", v.value_missing),
        ("typeMismatch", v.type_mismatch),
        ("patternMismatch", v.pattern_mismatch),
        ("tooLong", v.too_long),
        ("tooShort", v.too_short),
        ("rangeUnderflow", v.range_underflow),
        ("rangeOverflow", v.range_overflow),
        ("stepMismatch", v.step_mismatch),
        ("badInput", v.bad_input),
        ("customError", v.custom_error),
        ("valid", v.is_valid()),
    ] {
        init.property(js_string!(name), flag, boa_engine::property::Attribute::all());
    }
    Ok(init.build().into())
}

/// `el.validationMessage`: the page's own, or what is wrong, in the words of Chrome.
fn get_validation_message(this: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let h = NodeHandle::from_this(this)?;
    let (will, v, tag, kind) = {
        let doc = h.shared.borrow();
        let kind = doc.input_kind(h.id).unwrap_or_default();
        (starfish_style::will_validate(&doc, h.id), starfish_style::validity(&doc, h.id), doc.tag_name(h.id).map(str::to_string), kind)
    };
    let message = match () {
        _ if !will || v.is_valid() => "",
        _ if v.custom_error => return Ok(JsString::from(custom_validity_msg(ctx, h.id)).into()),
        _ if v.bad_input => "Please enter a number.",
        _ if v.value_missing => match kind {
            "checkbox" => "Please check this box if you want to proceed.",
            "radio" => "Please select one of these options.",
            "file" => "Please select a file.",
            _ if tag.as_deref() == Some("select") => "Please select an item in the list.",
            _ => "Please fill out this field.",
        },
        _ if v.type_mismatch && kind == "email" => "Please enter an email address.",
        _ if v.type_mismatch => "Please enter a URL.",
        _ if v.pattern_mismatch => "Please match the requested format.",
        _ if v.too_long => "Please shorten this text.",
        _ if v.too_short => "Please lengthen this text.",
        _ if v.range_underflow => "The value is too small.",
        _ if v.range_overflow => "The value is too large.",
        _ => "Please enter a valid value.",
    };
    Ok(JsString::from(message).into())
}

/// `el.willValidate`.
fn get_will_validate(this: &JsValue, _a: &[JsValue], _ctx: &mut Context) -> JsResult<JsValue> {
    let h = NodeHandle::from_this(this)?;
    let will = starfish_style::will_validate(&h.shared.borrow(), h.id);
    Ok(will.into())
}

/// `el.checkValidity()` / `el.reportValidity()` → true when the control is
/// valid (no built-in error flag and no custom error). No UI bubble.
fn check_validity(this: &JsValue, _a: &[JsValue], _ctx: &mut Context) -> JsResult<JsValue> {
    let h = NodeHandle::from_this(this)?;
    let doc = h.shared.borrow();
    Ok((!starfish_style::will_validate(&doc, h.id) || starfish_style::validity(&doc, h.id).is_valid()).into())
}

/// `el.setCustomValidity(msg)` → store (or clear, when empty) the custom error.
fn set_custom_validity(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let h = NodeHandle::from_this(this)?;
    let msg = arg_str(args, 0, ctx)?;
    h.shared.borrow_mut().update_control_state(h.id, |s| s.error = !msg.is_empty()); // E196-M1
    if let Some(state) = ctx.realm().host_defined().get::<super::DomState>() {
        let mut table = state.custom_validity.borrow_mut();
        if msg.is_empty() {
            table.remove(&h.id.index());
        } else {
            table.insert(h.id.index(), msg);
        }
    }
    Ok(JsValue::undefined())
}

/// E33-M2: `node.assignedSlot` → the `<slot>` this light child is distributed
/// into (wrapped), or `null`.
fn get_assigned_slot(this: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let h = NodeHandle::from_this(this)?;
    // E112-M1: a slot in a closed shadow tree is not exposed.
    let slot = {
        let doc = h.shared.borrow();
        doc.assigned_slot(h.id).filter(|&s| {
            doc.enclosing_shadow_root(s).and_then(|r| doc.shadow_mode(r)) != Some(ShadowMode::Closed)
        })
    };
    match slot {
        Some(s) => Ok(wrap_node(s, ctx)?.into()),
        None => Ok(JsValue::null()),
    }
}

fn remove_child(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let h = NodeHandle::from_this(this)?;
    let child = arg_node(args, 0)?;
    // E198-M1: one of another frame's document is not a child either.
    let removed = std::rc::Rc::ptr_eq(&h.shared, &child.shared)
        && h.shared.borrow_mut().remove_child(h.id, child.id).is_ok();
    if !removed {
        // E107-M4
        return Err(super::interfaces::dom_err(
            ctx,
            "NotFoundError",
            "The node to be removed is not a child of this node.",
        ));
    }
    super::observer::record_childlist(ctx, h.id, Vec::new(), vec![child.id]);
    Ok(args[0].clone())
}

fn insert_before(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let h = NodeHandle::from_this(this)?;
    if args.len() < 2 {
        return Err(super::type_err("insertBefore: 2 arguments required")); // E107-M4
    }
    crate::frames::adopt(ctx, args.first())?; // E99-M3
    let new = arg_child(args, 0, ctx)?;
    // Second arg may be a node or null (→ append).
    let reference = match args.get(1) {
        Some(v) if v.is_null() || v.is_undefined() => None,
        Some(_) => Some(crate::frames::own(ctx, arg_node(args, 1)?)?.id), // E99-M3
        None => None,
    };
    hierarchy_check(ctx, &h.shared.borrow(), h.id, new.id, reference, false)?; // E107-M4
                                                                               // Inserting before itself: the reference becomes its next sibling.
    let reference = reference
        .filter(|&r| r != new.id)
        .or_else(|| reference.and_then(|_| h.shared.borrow().next_sibling(new.id)));
    let added = {
        let mut doc = h.shared.borrow_mut();
        // E63-M2: a DocumentFragment argument moves its children, not itself.
        insert_flattening(&mut doc, h.id, new.id, reference)
    };
    if !added.is_empty() {
        record_inserted(ctx, h.id, added, Vec::new());
    }
    Ok(args[0].clone())
}

/// E232-M2: `parent.moveBefore(node, child)` (DOM "move"): as `insertBefore`, but the node
/// keeps its state: animations, the focus, a frame's document, an open popover.
// shortcut: nothing in a `<picture>` chooses again; have `resource.rs` do it when a page
// moves a `<source>`.
pub(crate) fn move_before(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let h = NodeHandle::from_this(&args[0])?;
    if args.len() < 3 {
        return Err(super::type_err("moveBefore: 2 arguments required"));
    }
    let node = arg_child(args, 1, ctx)?;
    let child = match &args[2] {
        v if v.is_null_or_undefined() => None,
        _ => Some(arg_node(args, 2)?),
    };
    let refused = |ctx: &mut Context, name: &str| Err(super::interfaces::dom_err(ctx, name, "The node cannot be moved there."));
    if !std::rc::Rc::ptr_eq(&h.shared, &node.shared) {
        return refused(ctx, "HierarchyRequestError");
    }
    let reference = child.as_ref().filter(|c| std::rc::Rc::ptr_eq(&c.shared, &h.shared)).map(|c| c.id);
    if child.is_some() && reference.is_none() {
        return refused(ctx, "NotFoundError");
    }
    let wrong = {
        let doc = h.shared.borrow();
        let movable = matches!(
            doc.kind(node.id),
            NodeKind::Element(_) | NodeKind::Text(_) | NodeKind::Comment(_) | NodeKind::ProcessingInstruction(..)
        );
        match pre_insert_error(&doc, h.id, node.id, reference, false) {
            None if !movable || tree_root(&doc, h.id) != tree_root(&doc, node.id) => Some("HierarchyRequestError"),
            wrong => wrong,
        }
    };
    if let Some(name) = wrong {
        return refused(ctx, name);
    }
    let reference = match reference {
        Some(r) if r == node.id => h.shared.borrow().next_sibling(r),
        r => r,
    };
    h.shared.borrow_mut().move_before(h.id, node.id, reference);
    super::animation::moved(ctx, node.id);
    super::observer::record_move(ctx, h.id, node.id);
    Ok(JsValue::undefined())
}

fn replace_child(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    // replaceChild(new, old) = insert new before old, then remove old.
    let h = NodeHandle::from_this(this)?;
    crate::frames::adopt(ctx, args.first())?; // E99-M3
    let new = arg_child(args, 0, ctx)?;
    let old = crate::frames::own(ctx, arg_node(args, 1)?)?; // E99-M3
    hierarchy_check(ctx, &h.shared.borrow(), h.id, new.id, Some(old.id), true)?; // E107-M4
    // E198-M1: a child of this that takes the place of another leaves its own first.
    if h.shared.borrow().parent(new.id) == Some(h.id) {
        let next = h.shared.borrow().next_sibling(new.id);
        h.shared.borrow_mut().detach(new.id);
        super::observer::record_childlist(ctx, h.id, Vec::new(), vec![new.id]);
        if new.id == old.id {
            let _ = h.shared.borrow_mut().insert_before(h.id, new.id, next);
            record_inserted(ctx, h.id, vec![new.id], Vec::new());
            return Ok(args[1].clone());
        }
    }
    let added = {
        let mut doc = h.shared.borrow_mut();
        let next = doc.next_sibling(old.id);
        let _ = doc.remove_child(h.id, old.id);
        insert_flattening(&mut doc, h.id, new.id, next)
    };
    record_inserted(ctx, h.id, added, vec![old.id]);
    // Return the removed (old) child.
    Ok(args[1].clone())
}

// --- E8-M1: innerHTML / outerHTML / cloneNode / insertAdjacentHTML / remove ---

/// First `<body>` element in a (throwaway) fragment document.
pub(crate) fn find_body(doc: &Document) -> Option<NodeId> {
    let mut stack = vec![doc.root()];
    while let Some(id) = stack.pop() {
        if doc.tag_name(id) == Some("body") {
            return Some(id);
        }
        for c in doc.children(id) {
            stack.push(c);
        }
    }
    None
}

/// Parse `html` as a throwaway document and return its `<body>`'s child ids.
/// It is for the node `context` of `doc`.
// E91-M5: in the document's mode (a no-quirks `<p><table>` closes the p).
/// `shadows`: with declarative shadow roots (E230-M1).
pub(crate) fn parse_fragment(html: &str, doc: &Document, context: NodeId, shadows: bool) -> (Document, Vec<NodeId>) {
    // Parsed in body context: a leading `<style>` / `<link>` / `<meta>` would
    // otherwise land in the fragment document's head and be lost.
    // shortcut: the context element (HTML §13.4) counts only for the parts of
    // tables (E108-M7).
    let context = doc.tag_name(context).unwrap_or("template");
    // E154-M4: what these hold is text, whatever is in it.
    let raw = match context {
        "script" | "style" | "xmp" | "iframe" | "noembed" | "noframes" => true,
        "noscript" if scripting(doc) => true,
        "textarea" | "title" => false,
        _ => return parse_markup(html, doc, context, shadows),
    };
    let text = html.replace("\r\n", "\n").replace('\r', "\n").replace('\0', "\u{fffd}");
    let mut frag = Document::new();
    if !raw {
        // Character references count, tags do not.
        let markup = format!("<textarea>\n{}", text.replace("</", "&lt;/"));
        let (frag, roots) = parse_markup(&markup, doc, "template", false);
        let roots = roots.first().map(|&r| frag.children(r)).unwrap_or_default();
        return (frag, roots);
    }
    let roots = if text.is_empty() { Vec::new() } else { vec![frag.create_text(&text)] };
    (frag, roots)
}

/// E157-M3: `parse_fragment` for `innerHTML` and `outerHTML`: in an `<html>` it gives a
/// head and a body.
fn parse_inner(html: &str, doc: &Document, context: NodeId, shadows: bool) -> (Document, Vec<NodeId>) {
    if doc.tag_name(context) != Some("html") {
        return parse_fragment(html, doc, context, shadows);
    }
    let frag = starfish_html::parse_in_mode(html, None, doc.mode(), scripting(doc), shadows);
    let root = frag.children(frag.root()).into_iter().find(|&n| frag.tag_name(n).is_some());
    let roots = root.map(|r| frag.children(r)).unwrap_or_default();
    (frag, roots)
}

/// Whether scripts run in `doc`: a sandbox may let none.
fn scripting(doc: &Document) -> bool {
    !starfish_net::csp::Csp::of(doc.csp()).sandboxed("allow-scripts")
}

fn parse_markup(html: &str, doc: &Document, context: &str, shadows: bool) -> (Document, Vec<NodeId>) {
    let frag = starfish_html::parse_in_mode(&format!("<body>{html}"), Some(context), doc.mode(), scripting(doc), shadows);
    let roots = find_body(&frag)
        .map(|b| frag.children(b))
        .unwrap_or_default();
    (frag, roots)
}

/// E198-M4: whether `h` is in a document of XML, whose `innerHTML` is XML too.
fn in_xml(ctx: &Context, h: &NodeHandle) -> bool {
    let host = ctx.realm().host_defined();
    host.get::<super::DomState>().is_some_and(|s| super::interfaces::xml_type(s, &h.shared.borrow(), h.id).is_some())
}

/// E198-M4: [`parse_inner`], or as XML where that is what the document is.
fn parse_markup_in(
    ctx: &mut Context,
    h: &NodeHandle,
    context: NodeId,
    markup: &str,
    shadows: bool,
) -> JsResult<(Document, Vec<NodeId>)> {
    if !in_xml(ctx, h) {
        return Ok(parse_inner(markup, &h.shared.borrow(), context, shadows));
    }
    let context = NodeHandle { shared: h.shared.clone(), id: context };
    super::xml::parse(ctx, &context, markup)
        .map_err(|why| super::interfaces::dom_err(ctx, "SyntaxError", &format!("Not well-formed: {why}")))
}

fn get_inner_html(this: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let h = NodeHandle::from_this(this)?;
    if in_xml(ctx, &h) {
        return Ok(JsString::from(super::xml::serialize_children(ctx, &h)).into());
    }
    let s = h.shared.borrow().inner_html(h.id);
    Ok(JsString::from(s).into())
}

fn get_outer_html(this: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let h = NodeHandle::from_this(this)?;
    if in_xml(ctx, &h) {
        return Ok(JsString::from(super::xml::serialize(ctx, &h)).into());
    }
    let s = h.shared.borrow().outer_html(h.id);
    Ok(JsString::from(s).into())
}

/// E198-M1: the markup of `innerHTML` and `outerHTML`: null is none.
fn markup_arg(args: &[JsValue], ctx: &mut Context) -> JsResult<String> {
    match args.first() {
        Some(v) if v.is_null() => Ok(String::new()),
        _ => arg_str(args, 0, ctx),
    }
}

fn set_inner_html(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let html = markup_arg(args, ctx)?;
    set_markup(NodeHandle::from_this(this)?, &html, false, ctx)
}

/// E230-M1: `setHTMLUnsafe(html)`: `innerHTML` with declarative shadow roots.
fn set_html_unsafe(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let html = arg_str(args, 0, ctx)?;
    set_markup(NodeHandle::from_this(this)?, &html, true, ctx)
}

/// E230-M1: `getHTML(node, serializable, shadowRoots)` of the shim.
pub(crate) fn get_html(_this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let h = arg_node(args, 0)?;
    if in_xml(ctx, &h) {
        return get_inner_html(&args[0], &[], ctx);
    }
    let serializable = args.get(1).is_some_and(JsValue::to_boolean);
    let mut shown = Vec::new();
    for root in args.iter().skip(2) {
        let root = NodeHandle::from_this(root)?;
        if std::rc::Rc::ptr_eq(&root.shared, &h.shared) {
            shown.push(root.id);
        }
    }
    let doc = h.shared.borrow();
    let s = doc.html_with_shadows(h.id, &|r| serializable && doc.shadow_flags(r).serializable || shown.contains(&r));
    Ok(JsString::from(s).into())
}

fn set_markup(h: NodeHandle, html: &str, shadows: bool, ctx: &mut Context) -> JsResult<JsValue> {
    let (frag, roots) = parse_markup_in(ctx, &h, h.id, html, shadows)?;

    let (target, removed, added) = {
        let mut doc = h.shared.borrow_mut();
        // E112-M3: a template's markup is its content.
        let target = match doc.tag_name(h.id) {
            Some("template") => doc.template_content(h.id),
            _ => h.id,
        };
        // Replace the target's children with the parsed fragment.
        let removed = doc.children(target);
        for c in &removed {
            doc.detach(*c);
        }
        let mut added = Vec::new();
        for r in roots {
            let new = doc.import_subtree(&frag, r);
            doc.append_child(target, new);
            added.push(new);
        }
        (target, removed, added)
    };
    super::observer::record_childlist(ctx, target, added.clone(), removed);
    super::custom_elements::react_parsed(ctx, &added);
    Ok(JsValue::undefined())
}

/// E144-M3: `el.outerHTML = html` replaces the element with the parsed nodes.
fn set_outer_html(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let h = NodeHandle::from_this(this)?;
    let html = markup_arg(args, ctx)?;
    let Some(parent) = h.shared.borrow().parent(h.id) else {
        return Ok(JsValue::undefined());
    };
    if matches!(h.shared.borrow().kind(parent), NodeKind::Document) {
        let message = "The element has no parent element.";
        return Err(super::interfaces::dom_err(ctx, "NoModificationAllowedError", message));
    }
    let (frag, roots) = parse_markup_in(ctx, &h, parent, &html, false)?;
    let added = {
        let mut doc = h.shared.borrow_mut();
        let next = doc.next_sibling(h.id);
        doc.detach(h.id);
        let mut added = Vec::new();
        for r in roots {
            let new = doc.import_subtree(&frag, r);
            let _ = doc.insert_before(parent, new, next);
            added.push(new);
        }
        added
    };
    super::observer::record_childlist(ctx, parent, added.clone(), vec![h.id]);
    super::custom_elements::react_parsed(ctx, &added);
    Ok(JsValue::undefined())
}

fn insert_adjacent_html(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let h = NodeHandle::from_this(this)?;
    let pos = arg_str(args, 0, ctx)?.to_ascii_lowercase();
    let html = arg_str(args, 1, ctx)?;
    // E198-M1: what cannot be done throws, before anything is parsed.
    let refused = match pos.as_str() {
        "afterbegin" | "beforeend" => None,
        "beforebegin" | "afterend" => {
            let doc = h.shared.borrow();
            let parent = doc.parent(h.id);
            let none = parent.is_none_or(|p| matches!(doc.kind(p), NodeKind::Document));
            none.then_some(("NoModificationAllowedError", "The element has no parent element."))
        }
        _ => Some(("SyntaxError", "The position is not one of the four.")),
    };
    if let Some((name, message)) = refused {
        return Err(super::interfaces::dom_err(ctx, name, message));
    }
    let outside = matches!(pos.as_str(), "beforebegin" | "afterend");
    let context = h.shared.borrow().parent(h.id).filter(|_| outside).unwrap_or(h.id);
    let (frag, roots) = match in_xml(ctx, &h) {
        true => parse_markup_in(ctx, &h, context, &html, false)?,
        false => parse_fragment(&html, &h.shared.borrow(), context, false),
    };

    // (target_parent, added ids) so we can record one childList mutation.
    let inserted: Option<(NodeId, Vec<NodeId>)> = {
        let mut doc = h.shared.borrow_mut();
        match pos.as_str() {
            "afterbegin" => {
                // Insert each before the current first child, preserving order.
                let first = doc.first_child(h.id);
                let mut added = Vec::new();
                for r in roots {
                    let new = doc.import_subtree(&frag, r);
                    let _ = doc.insert_before(h.id, new, first);
                    added.push(new);
                }
                Some((h.id, added))
            }
            "beforeend" => {
                let mut added = Vec::new();
                for r in roots {
                    let new = doc.import_subtree(&frag, r);
                    doc.append_child(h.id, new);
                    added.push(new);
                }
                Some((h.id, added))
            }
            _ => {
                let Some(parent) = doc.parent(h.id) else {
                    return Ok(JsValue::undefined());
                };
                let reference = match pos.as_str() {
                    "beforebegin" => Some(h.id),
                    _ => doc.next_sibling(h.id),
                };
                let mut added = Vec::new();
                for r in roots {
                    let new = doc.import_subtree(&frag, r);
                    let _ = doc.insert_before(parent, new, reference);
                    added.push(new);
                }
                Some((parent, added))
            }
        }
    };
    if let Some((parent, added)) = inserted {
        super::observer::record_childlist(ctx, parent, added.clone(), Vec::new());
        super::custom_elements::react_parsed(ctx, &added);
    }
    Ok(JsValue::undefined())
}

fn clone_node(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let h = NodeHandle::from_this(this)?;
    let deep = args.first().map(|v| v.to_boolean()).unwrap_or(false);
    let shadow = h.shared.borrow().shadow_mode(h.id).is_some(); // E230-M1
    if shadow {
        return Err(super::interfaces::dom_err(ctx, "NotSupportedError", "ShadowRoot nodes are not clonable."));
    }
    let new_id = {
        let mut doc = h.shared.borrow_mut();
        if deep {
            doc.clone_node_deep(h.id)
        } else {
            doc.clone_node_shallow(h.id)
        }
    };
    super::script::cloned(ctx, &h.shared, h.id, new_id); // E154-M1
    let owner = super::node_document(ctx, &h.shared.borrow(), h.id);
    super::set_owner(ctx, new_id, owner);
    if let Some(s) = ctx.realm().host_defined().get::<super::DomState>() {
        let xml = s.xml_docs.borrow().get(&h.id.index()).cloned(); // E232-M1
        xml.map(|d| s.xml_docs.borrow_mut().insert(new_id.index(), d));
    }
    super::custom_elements::react_cloned(ctx, new_id, Some(h.id)); // E144-M2
    Ok(wrap_node(new_id, ctx)?.into())
}

fn remove_self(this: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let h = NodeHandle::from_this(this)?;
    let parent = {
        let mut doc = h.shared.borrow_mut();
        let parent = doc.parent(h.id);
        doc.detach(h.id);
        parent
    };
    if let Some(parent) = parent {
        super::observer::record_childlist(ctx, parent, Vec::new(), vec![h.id]);
    }
    Ok(JsValue::undefined())
}

/// E107-M4: `parent.replaceChildren(...nodes)`: remove every child, then
/// append the nodes (strings become Text nodes).
fn replace_children(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let h = NodeHandle::from_this(this)?;
    let parsed = collect_args(args, ctx)?;
    check_args(ctx, &h, h.id, &parsed)?;
    // E198-M1: one node or many: many go through a fragment, so they leave where they
    // were, each with a record of its own, before anything here changes.
    if parsed.len() > 1 {
        for a in &parsed {
            let Arg::Node(id) = *a else { continue };
            let Some(from) = h.shared.borrow().parent(id) else { continue };
            h.shared.borrow_mut().detach(id);
            super::observer::record_childlist(ctx, from, Vec::new(), vec![id]);
        }
    }
    let (removed, added) = {
        let mut doc = h.shared.borrow_mut();
        let removed = doc.children(h.id);
        for &c in &removed {
            doc.detach(c);
        }
        let mut added = Vec::new();
        for a in parsed {
            if let Some(id) = materialize(&mut doc, a, h.id) {
                added.extend(append_flattening(&mut doc, h.id, id));
            }
        }
        (removed, added)
    };
    record_inserted(ctx, h.id, added, removed);
    Ok(JsValue::undefined())
}

// --- E19-M1: modern insertion (append/prepend/before/after/replaceWith) ---

/// A variadic argument to the insertion methods: an existing node, or a string
/// that becomes a Text node.
enum Arg {
    Node(NodeId),
    Text(String),
}

/// Phase 1 (ctx available): coerce each argument into an `Arg`. A value that is
/// a `NodeHandle` is taken by id; everything else is stringified.
fn collect_args(args: &[JsValue], ctx: &mut Context) -> JsResult<Vec<Arg>> {
    let is_node = |v: &JsValue| v.as_object().is_some_and(|o| o.is::<NodeHandle>());
    let mut out = Vec::with_capacity(args.len());
    // E146-M1: the strings first: a `toString` may move the nodes.
    for (i, v) in args.iter().enumerate().filter(|(_, v)| !is_node(v)) {
        if v.is_object() {
            refuse_attr(args, i, ctx)?;
        }
        out.push(Arg::Text(v.to_string(ctx)?.to_std_string_escaped()));
    }
    for (i, v) in args.iter().enumerate().filter(|(_, v)| is_node(v)) {
        crate::frames::adopt(ctx, Some(v))?; // E99-M3
        out.insert(i, Arg::Node(NodeHandle::from_this(v)?.id));
    }
    Ok(out)
}

/// Phase 2 (borrow_mut): materialize an `Arg` into a concrete node id to be
/// inserted under `parent`. A `Text` arg always yields a fresh text node; a
/// `Node` arg is skipped (`None`) when it is `parent` or an ancestor of it, to
/// avoid creating a cycle (mirrors `appendChild`/`insertBefore`'s guard).
fn materialize(doc: &mut Document, arg: Arg, parent: NodeId) -> Option<NodeId> {
    match arg {
        Arg::Node(id) if is_ancestor_or_self(doc, id, parent) => None,
        Arg::Node(id) => Some(id),
        Arg::Text(s) => Some(doc.create_text(&s)),
    }
}

/// E63-M2: append `node` under `parent`. If `node` is a `DocumentFragment` its
/// children are moved (in order) into `parent` and the fragment is left empty,
/// per the DOM "insert" algorithm; otherwise `node` itself is appended.
/// Returns the ids actually added (the moved children, or `[node]`).
fn append_flattening(doc: &mut Document, parent: NodeId, node: NodeId) -> Vec<NodeId> {
    if doc.is_document_fragment(node) {
        let kids = doc.children(node);
        for &c in &kids {
            doc.append_child(parent, c);
        }
        kids
    } else {
        doc.append_child(parent, node);
        vec![node]
    }
}

/// E63-M2: insert `node` under `parent` before `reference` (or append when
/// `reference` is `None`). A `DocumentFragment` is flattened: its children move
/// in order before the reference and the fragment is left empty.
fn insert_flattening(
    doc: &mut Document,
    parent: NodeId,
    node: NodeId,
    reference: Option<NodeId>,
) -> Vec<NodeId> {
    if doc.is_document_fragment(node) {
        let kids = doc.children(node);
        for &c in &kids {
            let _ = doc.insert_before(parent, c, reference);
        }
        kids
    } else {
        let _ = doc.insert_before(parent, node, reference);
        vec![node]
    }
}

/// E107-M4: the pre-insertion checks for the variadic insertion methods (DOM
/// "convert nodes into a node", then "ensure pre-insertion validity"): a
/// Document parent takes no text and at most one element in total.
fn check_args(ctx: &mut Context, h: &NodeHandle, parent: NodeId, args: &[Arg]) -> JsResult<()> {
    let err = {
        let doc = h.shared.borrow();
        let mut err = None;
        let mut elements = 0;
        for a in args {
            match a {
                Arg::Text(_) if matches!(doc.kind(parent), NodeKind::Document) => {
                    err = Some("HierarchyRequestError");
                }
                Arg::Text(_) => {}
                Arg::Node(id) => {
                    err = err.or_else(|| pre_insert_error(&doc, parent, *id, None, false));
                    let kids = if doc.is_document_fragment(*id) {
                        doc.children(*id)
                    } else {
                        vec![*id]
                    };
                    elements += kids.iter().filter(|&&k| doc.tag_name(k).is_some()).count();
                }
            }
        }
        if matches!(doc.kind(parent), NodeKind::Document) && elements > 1 {
            err = Some("HierarchyRequestError");
        }
        err
    };
    match err {
        Some(name) => Err(super::interfaces::dom_err(
            ctx,
            name,
            "The operation would yield an incorrect node tree.",
        )),
        None => Ok(()),
    }
}

/// E107-M4: insert `args` (in order, fragments flattened) under `parent`
/// before `reference`; returns the ids added.
fn insert_args(
    doc: &mut Document,
    parent: NodeId,
    args: Vec<Arg>,
    reference: Option<NodeId>,
) -> Vec<NodeId> {
    let mut added = Vec::new();
    for a in args {
        if let Some(id) = materialize(doc, a, parent) {
            added.extend(insert_flattening(doc, parent, id, reference));
        }
    }
    added
}

fn append(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let h = NodeHandle::from_this(this)?;
    let parsed = collect_args(args, ctx)?;
    check_args(ctx, &h, h.id, &parsed)?;
    let added = insert_args(&mut h.shared.borrow_mut(), h.id, parsed, None);
    if !added.is_empty() {
        record_inserted(ctx, h.id, added, Vec::new());
    }
    Ok(JsValue::undefined())
}

fn prepend(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let h = NodeHandle::from_this(this)?;
    let parsed = collect_args(args, ctx)?;
    check_args(ctx, &h, h.id, &parsed)?;
    let added = {
        let mut doc = h.shared.borrow_mut();
        // The first child that is not itself being inserted (E107-M4).
        let mut first = doc.first_child(h.id);
        while let Some(f) =
            first.filter(|f| parsed.iter().any(|a| matches!(a, Arg::Node(n) if n == f)))
        {
            first = doc.next_sibling(f);
        }
        insert_args(&mut doc, h.id, parsed, first)
    };
    if !added.is_empty() {
        record_inserted(ctx, h.id, added, Vec::new());
    }
    Ok(JsValue::undefined())
}

/// Whether `id` is one of the node arguments.
fn in_args(args: &[Arg], id: NodeId) -> bool {
    args.iter().any(|a| matches!(a, Arg::Node(n) if *n == id))
}

/// E107-M4: `before` / `after` / `replaceWith` per DOM "ChildNode": the
/// reference is the nearest sibling that is not itself an argument.
fn child_node_insert(
    this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
    mode: u8,
) -> JsResult<JsValue> {
    const BEFORE: u8 = 0;
    const REPLACE: u8 = 2;
    let h = NodeHandle::from_this(this)?;
    let parsed = collect_args(args, ctx)?;
    let Some(parent) = h.shared.borrow().parent(h.id) else {
        return Ok(JsValue::undefined());
    };
    check_args(ctx, &h, parent, &parsed)?;
    let (added, removed) = {
        let mut doc = h.shared.borrow_mut();
        let reference = if mode == BEFORE {
            let mut prev = doc.prev_sibling(h.id);
            while let Some(p) = prev.filter(|&p| in_args(&parsed, p)) {
                prev = doc.prev_sibling(p);
            }
            // Detach the arguments first so `prev`'s next sibling is final.
            for a in &parsed {
                if let Arg::Node(n) = a {
                    if !is_ancestor_or_self(&doc, *n, parent) {
                        doc.detach(*n);
                    }
                }
            }
            match prev {
                Some(p) => doc.next_sibling(p),
                None => doc.first_child(parent),
            }
        } else {
            let mut next = doc.next_sibling(h.id);
            while let Some(n) = next.filter(|&n| in_args(&parsed, n)) {
                next = doc.next_sibling(n);
            }
            next
        };
        let mut removed = Vec::new();
        if mode == REPLACE && doc.parent(h.id) == Some(parent) && !in_args(&parsed, h.id) {
            doc.detach(h.id);
            removed.push(h.id);
        }
        (insert_args(&mut doc, parent, parsed, reference), removed)
    };
    if !added.is_empty() || !removed.is_empty() {
        record_inserted(ctx, parent, added, removed);
    }
    Ok(JsValue::undefined())
}

fn before(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    child_node_insert(this, args, ctx, 0)
}

fn after(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    child_node_insert(this, args, ctx, 1)
}

fn replace_with(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    child_node_insert(this, args, ctx, 2)
}

// --- E19-M1: selector matching (matches / closest) ---

fn matches(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let h = NodeHandle::from_this(this)?;
    let sel = selector_arg(args, ctx)?;
    let sels = selectors_or_throw(&sel, ctx)?; // E96-M2
    let doc = h.shared.borrow();
    if doc.tag_name(h.id).is_none() {
        return Ok(JsValue::from(false));
    }
    Ok(JsValue::from(
        starfish_style::with_scope(h.id, || sels.iter().any(|s| matches_selector(&doc, h.id, s))),
    ))
}

fn closest(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let h = NodeHandle::from_this(this)?;
    let sel = selector_arg(args, ctx)?;
    let sels = selectors_or_throw(&sel, ctx)?; // E96-M2
    let found = {
        let doc = h.shared.borrow();
        let mut cur = Some(h.id);
        let mut found = None;
        while let Some(n) = cur {
            let matched = || sels.iter().any(|s| matches_selector(&doc, n, s));
            if doc.tag_name(n).is_some() && starfish_style::with_scope(h.id, matched) {
                found = Some(n);
                break;
            }
            // E153-M8: not out of a shadow tree.
            cur = doc.parent(n).filter(|&p| doc.shadow_mode(p).is_none());
        }
        found
    };
    wrap_opt(found, ctx)
}

fn get_first_element_child(this: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let h = NodeHandle::from_this(this)?;
    let id = {
        let doc = h.shared.borrow();
        let first = doc.first_child(h.id);
        first.filter(|&c| doc.tag_name(c).is_some())
            .or_else(|| first.and_then(|c| doc.next_element_sibling(c))) // E146-M2
    };
    wrap_opt(id, ctx)
}

fn get_last_element_child(this: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let h = NodeHandle::from_this(this)?;
    let id = {
        let doc = h.shared.borrow();
        let last = doc.last_child(h.id);
        last.filter(|&c| doc.tag_name(c).is_some())
            .or_else(|| last.and_then(|c| doc.prev_element_sibling(c))) // E146-M2
    };
    wrap_opt(id, ctx)
}

fn get_next_element_sibling(
    this: &JsValue,
    _a: &[JsValue],
    ctx: &mut Context,
) -> JsResult<JsValue> {
    let h = NodeHandle::from_this(this)?;
    let id = h.shared.borrow().next_element_sibling(h.id);
    wrap_opt(id, ctx)
}

fn get_prev_element_sibling(
    this: &JsValue,
    _a: &[JsValue],
    ctx: &mut Context,
) -> JsResult<JsValue> {
    let h = NodeHandle::from_this(this)?;
    let id = h.shared.borrow().prev_element_sibling(h.id);
    wrap_opt(id, ctx)
}

fn get_child_element_count(
    this: &JsValue,
    _a: &[JsValue],
    _ctx: &mut Context,
) -> JsResult<JsValue> {
    let h = NodeHandle::from_this(this)?;
    let doc = h.shared.borrow();
    let n = doc
        .children(h.id)
        .into_iter()
        .filter(|&c| doc.tag_name(c).is_some())
        .count();
    Ok(JsValue::from(n as u32))
}

// --- E57-M2: node-relationship queries + adjacent insert ---

/// `node.contains(other)` → true if `other` is `node` itself or a descendant.
fn contains(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let h = NodeHandle::from_this(this)?;
    // A null/undefined argument (or non-node) is not contained. E99-M3: nor
    // is a node of another frame's document.
    let Ok(other) = arg_node(args, 0).and_then(|n| crate::frames::own(ctx, n)) else {
        return Ok(JsValue::from(false));
    };
    let doc = h.shared.borrow();
    Ok(JsValue::from(is_ancestor_or_self(&doc, h.id, other.id)))
}

/// E146-M2: whether `a` is before `b` in their tree, where neither is in the other.
fn precedes(doc: &Document, a: NodeId, b: NodeId) -> bool {
    let up = |n| std::iter::successors(Some(n), |&n| doc.parent(n)).collect::<Vec<_>>();
    let (a, b) = (up(a), up(b));
    let shared = a.iter().rev().zip(b.iter().rev()).take_while(|(a, b)| a == b).count();
    // The children of the nearest node both are in.
    let (a, b) = (a[a.len() - 1 - shared], b[b.len() - 1 - shared]);
    // From both at once: it takes no longer than they are apart.
    let mut after = (doc.next_sibling(a), doc.next_sibling(b));
    loop {
        match after {
            (Some(n), _) if n == b => return true,
            (_, Some(n)) if n == a => return false,
            (None, _) => return false,
            (_, None) => return true,
            (Some(x), Some(y)) => after = (doc.next_sibling(x), doc.next_sibling(y)),
        }
    }
}

/// The topmost ancestor (the tree root) reachable from `id`.
fn tree_root(doc: &Document, id: NodeId) -> NodeId {
    let mut cur = id;
    while let Some(p) = doc.parent(cur) {
        cur = p;
    }
    cur
}

/// `node.compareDocumentPosition(other)` → bitmask (MVP):
/// DISCONNECTED=1, PRECEDING=2, FOLLOWING=4, CONTAINS=8, CONTAINED_BY=16.
fn compare_document_position(
    this: &JsValue,
    args: &[JsValue],
    _ctx: &mut Context,
) -> JsResult<JsValue> {
    const DISCONNECTED: u32 = 1;
    const PRECEDING: u32 = 2;
    const FOLLOWING: u32 = 4;
    const CONTAINS: u32 = 8;
    const CONTAINED_BY: u32 = 16;

    let h = NodeHandle::from_this(this)?;
    const SPECIFIC: u32 = 32;

    let other = arg_node(args, 0)?;
    // E232-M1: in another tree: before or after, always the same.
    let apart = |before| Ok(JsValue::from(DISCONNECTED | SPECIFIC | if before { PRECEDING } else { FOLLOWING }));
    if !std::rc::Rc::ptr_eq(&h.shared, &other.shared) {
        return apart(std::rc::Rc::as_ptr(&other.shared) < std::rc::Rc::as_ptr(&h.shared));
    }
    let doc = h.shared.borrow();
    let (this_id, other_id) = (h.id, other.id);
    if this_id == other_id {
        return Ok(JsValue::from(0u32));
    }
    // Different trees → DISCONNECTED.
    if tree_root(&doc, this_id) != tree_root(&doc, other_id) {
        return apart(other_id.index() < this_id.index());
    }
    // Not through a shadow root.
    let shadow = |n| doc.shadow_mode(n).map(|_| n).or_else(|| doc.enclosing_shadow_root(n));
    if shadow(this_id) != shadow(other_id) {
        return apart(other_id.index() < this_id.index());
    }
    // The result describes `other`'s position relative to `this`. If `other` is
    // a descendant of `this`, `other` is CONTAINED_BY `this` (and FOLLOWING in
    // document order). If `other` is an ancestor, it CONTAINS `this` (PRECEDING).
    if is_ancestor_or_self(&doc, this_id, other_id) {
        return Ok(JsValue::from(CONTAINED_BY | FOLLOWING));
    }
    if is_ancestor_or_self(&doc, other_id, this_id) {
        return Ok(JsValue::from(CONTAINS | PRECEDING));
    }
    Ok(JsValue::from(if precedes(&doc, other_id, this_id) { PRECEDING } else { FOLLOWING }))
}

/// `node.isConnected` → true if the node's tree root is the document root.
fn get_is_connected(this: &JsValue, _a: &[JsValue], _ctx: &mut Context) -> JsResult<JsValue> {
    let h = NodeHandle::from_this(this)?;
    let doc = h.shared.borrow();
    Ok(JsValue::from(tree_root(&doc, h.id) == doc.root()))
}

/// E123-M3: DOM "insert adjacent": where `node` goes for `pos` relative to
/// `el`, as (parent, reference child); `Ok(None)` when it needs a parent `el`
/// lacks; `Err` (a `SyntaxError`) for another position.
fn adjacent_spot(
    doc: &Document,
    el: NodeId,
    pos: &str,
) -> Result<Option<(NodeId, Option<NodeId>)>, ()> {
    Ok(match pos.to_ascii_lowercase().as_str() {
        "beforebegin" => doc.parent(el).map(|p| (p, Some(el))),
        "afterbegin" => Some((el, doc.first_child(el))),
        "beforeend" => Some((el, None)),
        "afterend" => doc.parent(el).map(|p| (p, doc.next_sibling(el))),
        _ => return Err(()),
    })
}

/// E123-M3: insert `node` (made by `make` once the position is known good)
/// next to `this`; the inserted id, or `None` for a missing parent.
fn insert_adjacent(
    this: &JsValue,
    pos: &str,
    ctx: &mut Context,
    make: impl FnOnce(&mut Document) -> NodeId,
) -> JsResult<Option<NodeId>> {
    let h = NodeHandle::from_this(this)?;
    let spot = adjacent_spot(&h.shared.borrow(), h.id, pos);
    let Ok(spot) = spot else {
        return Err(super::interfaces::dom_err(
            ctx,
            "SyntaxError",
            "Invalid position for insertAdjacent.",
        ));
    };
    let Some((parent, reference)) = spot else {
        return Ok(None);
    };
    let node = make(&mut h.shared.borrow_mut());
    hierarchy_check(ctx, &h.shared.borrow(), parent, node, reference, false)?;
    let mut doc = h.shared.borrow_mut();
    let reference = if reference == Some(node) {
        doc.next_sibling(node)
    } else {
        reference
    };
    let _ = doc.insert_before(parent, node, reference);
    drop(doc);
    record_inserted(ctx, parent, vec![node], Vec::new());
    Ok(Some(node))
}

/// `el.insertAdjacentElement(position, element)` → inserts `element` and returns
/// it (or `null` if the position could not be satisfied).
fn insert_adjacent_element(
    this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> JsResult<JsValue> {
    let pos = arg_str(args, 0, ctx)?;
    crate::frames::adopt(ctx, args.get(1))?; // E99-M3
    let element = arg_node(args, 1)?;
    if element.shared.borrow().tag_name(element.id).is_none() {
        return Err(JsNativeError::typ()
            .with_message("parameter 2 is not of type 'Element'")
            .into());
    }
    let inserted = insert_adjacent(this, &pos, ctx, |_| element.id)?;
    Ok(if inserted.is_some() {
        args[1].clone()
    } else {
        JsValue::null()
    })
}

/// `el.insertAdjacentText(position, text)` → creates a Text node and inserts it.
/// Returns `undefined`.
fn insert_adjacent_text(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let pos = arg_str(args, 0, ctx)?;
    let text = arg_str(args, 1, ctx)?;
    insert_adjacent(this, &pos, ctx, |doc| doc.create_text(&text))?;
    Ok(JsValue::undefined())
}

/// E81-M2: `el.focus()`. E108-M5: the focus moves at once; html.js checks
/// first that `el` can take it.
fn focus(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let h = NodeHandle::from_this(this)?;
    let stay = match args.first().and_then(JsValue::as_object) {
        Some(options) => options.get(js_string!("preventScroll"), ctx)?.to_boolean(),
        None => false,
    };
    move_focus(ctx, &h.shared, Some(h.id));
    let has = h.shared.borrow().interaction().focus == Some(h.id);
    if has {
        super::view::focused(ctx, h.id, stay); // E226-M4
    }
    Ok(JsValue::undefined())
}

/// E81-M2: `el.blur()` — only when `el` is the focused element.
fn blur(this: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let h = NodeHandle::from_this(this)?;
    let has = |doc: &Document| {
        doc.interaction().focus == Some(h.id) || doc.delegates_focus(h.id) && doc.focus_in_shadow(h.id) // E194-M3
    };
    let has = has(&h.shared.borrow());
    if has {
        move_focus(ctx, &h.shared, None);
    }
    Ok(JsValue::undefined())
}

/// E108-M5: HTML's "focus update steps": `blur` and `focusout` at the element
/// that had the focus, then `focus` and `focusin` at `to`; the embedder is told
/// afterwards.
pub(crate) fn move_focus(ctx: &mut Context, shared: &SharedDoc, to: Option<NodeId>) {
    let old = shared.borrow().interaction().focus;
    if old != to && change_focus(ctx, shared, to, None) {
        super::navigation::request(ctx, crate::HostRequest::Focused(to));
    }
}

/// [`move_focus`] without telling the embedder, who did it when it gives `errors`, for
/// those of the listeners (E157-M7).
/// Returns whether `to` has the focus then: a listener that moved it has the last word.
pub(crate) fn change_focus(
    ctx: &mut Context,
    shared: &SharedDoc,
    to: Option<NodeId>,
    mut errors: Option<&mut Vec<String>>,
) -> bool {
    let by_user = errors.is_some();
    let old = shared.borrow().interaction().focus;
    let set = |f| {
        let mut doc = shared.borrow_mut();
        let mut i = doc.interaction();
        i.focus = f;
        // A script moves the focus on: it shows as much as it did.
        i.by_pointer &= old.is_some() || by_user;
        doc.set_interaction(i);
    };
    let mut fire = |ctx: &mut Context, n: NodeId, ty: &str| {
        let related = if to == Some(n) { old } else { to };
        let init = crate::EventInit { related, ..Default::default() };
        let thrown = super::event::dispatch_from_host(n, ty, init, ctx).1;
        if let Some(errors) = &mut errors {
            errors.extend(thrown);
        }
    };
    set(None);
    if let Some(o) = old {
        fire(ctx, o, "blur");
        fire(ctx, o, "focusout");
    }
    // E153-M3: a listener that moved the focus has the last word.
    if shared.borrow().interaction().focus.is_some() {
        return false;
    }
    if let Some(n) = to {
        set(Some(n));
        super::selection::enter_host(ctx, n); // E153-M9, E192-M4: also with Tab
        fire(ctx, n, "focus");
        fire(ctx, n, "focusin");
        return shared.borrow().interaction().focus == to;
    }
    true
}
