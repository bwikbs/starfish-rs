//! E101-M4: the script side of `contenteditable`: `contentEditable` /
//! `isContentEditable`, `document.designMode`, and `document.execCommand`
//! with the `queryCommand*` family. The edits themselves are
//! `starfish_dom::editing`'s, shared with the window's typing; a command
//! fires `input` (no `beforeinput`) at the editing host.
// shortcut: the commands change the tree without mutation records (a
// `MutationObserver` does not see them); record them when a page observes
// its editor.

use boa_engine::object::ObjectInitializer;
use boa_engine::property::Attribute;
use boa_engine::{js_string, Context, JsResult, JsString, JsValue};
use starfish_dom::editing::{self, Edit};
use starfish_dom::NodeId;

use super::members::{attr_get, attr_set, define};
use super::node::arg_str;
use super::{wrap_node, DomState, NodeHandle};

pub(crate) fn install(ctx: &mut Context) -> JsResult<()> {
    define(
        ctx,
        "HTMLElement",
        &[],
        &[
            (
                "contentEditable",
                get_content_editable,
                Some(set_content_editable),
            ),
            ("isContentEditable", get_is_content_editable, None),
        ],
    )?;
    define(
        ctx,
        "Document",
        &[
            ("execCommand", 1, exec_command),
            ("queryCommandSupported", 1, query_supported),
            ("queryCommandEnabled", 1, query_enabled),
            ("queryCommandState", 1, query_state),
            ("queryCommandIndeterm", 1, |_t, _a, _c| Ok(false.into())),
            ("queryCommandValue", 1, |_t, _a, _c| {
                Ok(js_string!("").into())
            }),
        ],
        &[("designMode", get_design_mode, Some(set_design_mode))],
    )
}

fn get_content_editable(this: &JsValue, _a: &[JsValue], _c: &mut Context) -> JsResult<JsValue> {
    let v = attr_get(this, "contenteditable")?.map(|v| v.to_ascii_lowercase());
    let state = match v.as_deref() {
        Some("" | "true") => "true",
        Some("false") => "false",
        Some("plaintext-only") => "plaintext-only",
        _ => "inherit",
    };
    Ok(JsString::from(state).into())
}

fn set_content_editable(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let v = arg_str(args, 0, ctx)?.to_ascii_lowercase();
    match v.as_str() {
        "inherit" => attr_set(this, "contenteditable", None, ctx),
        "true" | "false" | "plaintext-only" => attr_set(this, "contenteditable", Some(&v), ctx),
        _ => {
            let msg = "The value provided is not 'true', 'false', 'plaintext-only' or 'inherit'.";
            Err(super::interfaces::dom_err(ctx, "SyntaxError", msg))
        }
    }
}

fn get_is_content_editable(this: &JsValue, _a: &[JsValue], _c: &mut Context) -> JsResult<JsValue> {
    let h = NodeHandle::from_this(this)?;
    let editable = editing::editing_host(&h.shared.borrow(), h.id).is_some();
    Ok(editable.into())
}

fn get_design_mode(this: &JsValue, _a: &[JsValue], _c: &mut Context) -> JsResult<JsValue> {
    let on = NodeHandle::from_this(this)?.shared.borrow().design_mode();
    Ok(JsString::from(if on { "on" } else { "off" }).into())
}

fn set_design_mode(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let (h, v) = (NodeHandle::from_this(this)?, arg_str(args, 0, ctx)?);
    for (name, on) in [("on", true), ("off", false)] {
        if v.eq_ignore_ascii_case(name) {
            h.shared.borrow_mut().set_design_mode(on);
        }
    }
    Ok(JsValue::undefined())
}

/// The edit a command name stands for (`selectAll` is none: see `exec_command`).
fn edit_of<'a>(name: &str, value: &'a str) -> Option<Edit<'a>> {
    Some(match name.to_ascii_lowercase().as_str() {
        "inserttext" => Edit::InsertText(value),
        "delete" => Edit::DeleteBackward,
        "forwarddelete" => Edit::DeleteForward,
        "insertparagraph" => Edit::InsertParagraph,
        "insertlinebreak" => Edit::InsertLineBreak,
        "bold" => Edit::Format("b"),
        "italic" => Edit::Format("i"),
        "underline" => Edit::Format("u"),
        // E110-M3
        "strikethrough" => Edit::Format("s"),
        "subscript" => Edit::Format("sub"),
        "superscript" => Edit::Format("sup"),
        "createlink" => Edit::Link(value),
        "unlink" => Edit::Unlink,
        "inserthorizontalrule" => Edit::InsertElement("hr", value),
        "insertimage" => Edit::InsertElement("img", value),
        _ => return None,
    })
}

/// The focused element: where a command's caret is when nothing is selected.
/// A `focus()` the script asked for in this task counts (the embedder acts
/// on it only afterwards).
fn focus_hint(h: &NodeHandle, ctx: &Context) -> Option<NodeId> {
    let host = ctx.realm().host_defined();
    let asked = host.get::<DomState>().and_then(|s| {
        s.requests.borrow().iter().rev().find_map(|r| match r {
            crate::HostRequest::Focus(f) => Some(*f),
            _ => None,
        })
    });
    asked.unwrap_or_else(|| h.shared.borrow().interaction().focus)
}

/// `(document, command name, focus hint)` of a `queryCommand*` / `execCommand`.
fn command(
    this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> JsResult<(NodeHandle, String, Option<NodeId>)> {
    let (h, name) = (NodeHandle::from_this(this)?, arg_str(args, 0, ctx)?);
    let hint = focus_hint(&h, ctx);
    Ok((h, name, hint))
}

fn query_supported(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let name = arg_str(args, 0, ctx)?;
    Ok((["selectall", "inserthtml"].iter().any(|n| name.eq_ignore_ascii_case(n)) || edit_of(&name, "").is_some()).into())
}

fn query_enabled(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let (h, name, hint) = command(this, args, ctx)?;
    let editable = editing::target(&h.shared.borrow(), hint).is_some();
    let enabled =
        name.eq_ignore_ascii_case("selectall") || (edit_of(&name, "").is_some() || name.eq_ignore_ascii_case("inserthtml")) && editable;
    Ok(enabled.into())
}

fn query_state(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let (h, name, hint) = command(this, args, ctx)?;
    let on = match edit_of(&name, "") {
        Some(Edit::Format(tag)) => editing::format_state(&h.shared.borrow(), hint, tag),
        _ => false,
    };
    Ok(on.into())
}

/// `document.execCommand(name, showUI, value)`: true when the command is
/// supported and enabled (the selection, or the focus, is in an editing
/// host).
fn exec_command(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let (h, name, hint) = command(this, args, ctx)?;
    if name.eq_ignore_ascii_case("selectall") {
        return Ok(editing::select_all(&mut h.shared.borrow_mut(), hint).into());
    }
    let value = arg_str(args, 2, ctx)?;
    let host = editing::target(&h.shared.borrow(), hint).map(|t| t.0);
    let Some(host) = host else { return Ok(false.into()) };
    // E192-M3: the page's own markup: as with `innerHTML`, no script in it runs.
    let html = name.eq_ignore_ascii_case("inserthtml");
    let plain = editing::plain_text(&h.shared.borrow(), host);
    let text = (html && plain).then(|| {
        let doc = starfish_html::parse(&value);
        starfish_layout::rendered_text(&doc, &starfish_style::style_tree(&doc, &[]), doc.root())
    });
    let nodes = (html && !plain).then(|| super::node::parse_fragment(&value, &h.shared.borrow(), host, false));
    let edit = match (&text, &nodes) {
        (Some(text), _) => Some(Edit::InsertText(text)),
        (_, Some((doc, roots))) => Some(Edit::InsertNodes(doc, roots)),
        _ => edit_of(&name, &value),
    };
    let Some(edit) = edit else { return Ok(false.into()) };
    let nodes = editing::white_space_of(&h.shared.borrow(), hint, edit);
    let ws = nodes.map(|nodes| {
        nodes.map(|id| {
            let el = NodeHandle { shared: h.shared.clone(), id };
            let style = super::computed::style_of(&el, None, ctx).map(|s| s.0);
            style.and_then(|s| starfish_style::serialize::value(&s, None, "white-space")).unwrap_or_default()
        })
    });
    let changed = editing::apply_with(&mut h.shared.borrow_mut(), hint, edit, &ws);
    super::observer::record_edits(ctx); // E153-M9
    if changed {
        let (ty, data) = edit.input_type();
        let data = data.map_or(JsValue::null(), |d| JsString::from(d).into());
        let init = ObjectInitializer::new(ctx)
            .property(js_string!("bubbles"), true, Attribute::all())
            .property(
                js_string!("inputType"),
                JsString::from(ty),
                Attribute::all(),
            )
            .property(js_string!("data"), data, Attribute::all())
            .build();
        let event = super::event::construct("InputEvent", "input", init, ctx);
        let node = wrap_node(host, ctx)?;
        let handle = NodeHandle {
            shared: h.shared.clone(),
            id: host,
        };
        super::event::dispatch(&node.into(), host.index(), Some(handle), &event, ctx);
    }
    Ok(true.into())
}
