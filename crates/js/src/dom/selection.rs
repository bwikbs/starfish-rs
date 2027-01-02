//! E101-M2: the Selection API (`getSelection()`, `document.getSelection()`).
//!
//! The selection itself is `Document::selection` (anchor and focus), which
//! the host reads (highlight, copy) and writes (a drag) too. `selection.js`
//! holds the `Selection` interface; the natives here read and write the
//! document's selection, keep the `Range` object associated with it (what
//! `getRangeAt(0)` returns: the one `addRange` was given, else one made on
//! demand and brought up to date when the host moved the selection) and
//! queue `selectionchange`.
// (E223-M1: the document moves its points when the tree changes.)

use std::cmp::Ordering;

use boa_engine::object::builtins::JsArray;
use boa_engine::object::ObjectInitializer;
use boa_engine::{
    js_string, Context, Finalize, JsObject, JsResult, JsString, JsValue, NativeFunction,
    Trace,
};
use starfish_dom::{DocSelection, Document, NodeId, Position};

use super::range::{compare_in, node_length, points_of, set_points, text_between_as};
use super::{wrap_node, DomState, NodeHandle};

const SHIM: &str = include_str!("selection.js");

/// The script side of the selection ([`DomState::selection`]).
#[derive(Trace, Finalize, Default)]
pub(crate) struct SelectionState {
    /// The `Range` object associated with the selection.
    range: Option<JsObject>,
    /// A `selectionchange` task is queued.
    #[unsafe_ignore_trace]
    pending: bool,
    /// E153-M9: the selection scripts heard of, or will.
    #[unsafe_ignore_trace]
    told: Option<DocSelection>,
}

/// Evaluate `selection.js` with the natives.
pub(crate) fn install(ctx: &mut Context, document: &JsObject) -> JsResult<()> {
    let shim = ctx.eval_shared(SHIM)?;
    let shim = shim
        .as_callable()
        .ok_or_else(|| super::type_err("selection shim is not a function"))?;
    let f = NativeFunction::from_fn_ptr;
    let native = ObjectInitializer::new(ctx)
        .function(f(get), js_string!("get"), 0)
        .function(f(set), js_string!("set"), 4)
        .function(f(clear), js_string!("clear"), 0)
        .function(f(add), js_string!("add"), 1)
        .function(f(range), js_string!("range"), 0)
        .function(f(cmp), js_string!("cmp"), 5)
        .function(f(text), js_string!("text"), 0)
        .function(f(next), js_string!("next"), 3)
        .function(f(in_doc), js_string!("inDoc"), 1)
        .function(super::on_arg(index), js_string!("index"), 1)
        .build();
    shim.call(&JsValue::undefined(), &[native.into(), document.clone().into()], ctx)?;
    Ok(())
}

fn with_state<R>(ctx: &Context, f: impl FnOnce(&DomState) -> R) -> Option<R> {
    ctx.realm().host_defined().get::<DomState>().map(f)
}

fn in_document(doc: &Document, n: NodeId) -> bool {
    std::iter::successors(Some(n), |&n| doc.parent(n)).last() == Some(doc.root())
}

/// The selection as scripts see it: (anchor, focus), offsets clamped; `None`
/// when there is none or a point's node is not in the document.
fn current(ctx: &Context) -> Option<((NodeId, u32), (NodeId, u32))> {
    with_state(ctx, |s| {
        let doc = s.doc.borrow();
        let sel = doc.selection()?;
        let point = |p: Position| {
            in_document(&doc, p.node).then(|| (p.node, p.offset.min(node_length(&doc, p.node))))
        };
        Some((point(sel.anchor)?, point(sel.focus)?))
    })?
}

/// `current` in tree order: (start, end, whether the focus is the start).
fn ordered(ctx: &Context) -> Option<((NodeId, u32), (NodeId, u32), bool)> {
    let (anchor, focus) = current(ctx)?;
    let backward = with_state(ctx, |s| compare_in(&s.doc.borrow(), anchor, focus, true))?
        == Some(Ordering::Greater);
    Some(if backward { (focus, anchor, true) } else { (anchor, focus, false) })
}

/// Set the document's selection; queue one `selectionchange` task on the
/// document when it changed.
fn write(ctx: &mut Context, selection: Option<((NodeId, u32), (NodeId, u32))>) {
    let position = |(node, offset)| Position { node, offset };
    let selection =
        selection.map(|(a, f)| DocSelection { anchor: position(a), focus: position(f) });
    with_state(ctx, |s| s.doc.borrow_mut().set_selection(selection));
    moved(ctx, false);
}

/// E153-M9: queue `selectionchange` when the selection is not the one scripts heard of: they
/// or the user (whose drag has `told` it) moved it, or an edit did.
pub(crate) fn moved(ctx: &mut Context, told: bool) {
    let queue = with_state(ctx, |s| {
        let now = s.doc.borrow().selection();
        let mut state = s.selection.borrow_mut();
        let changed = std::mem::replace(&mut state.told, now) != now;
        changed && !told && !std::mem::replace(&mut state.pending, true)
    });
    if queue == Some(true) {
        let fire = NativeFunction::from_fn_ptr(fire).to_js_function(ctx.realm());
        super::timer::enqueue(ctx, fire.into(), 0, None, false, &[]);
    }
}

/// The queued task: `selectionchange` at the document.
fn fire(_t: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    with_state(ctx, |s| s.selection.borrow_mut().pending = false);
    let shared = super::doc_state_shared(ctx)?;
    let root = shared.borrow().root();
    let document = wrap_node(root, ctx)?;
    let event = super::event::build_event("selectionchange", false, ctx);
    let handle = NodeHandle { shared, id: root };
    super::event::dispatch(&document.into(), root.index(), Some(handle), &event, ctx);
    Ok(JsValue::undefined())
}

/// E153-M9: an editing host that got the focus has the selection in it.
pub(crate) fn enter_host(ctx: &mut Context, host: NodeId) {
    let start = with_state(ctx, |s| {
        let doc = s.doc.borrow();
        let has = |n| starfish_dom::editing::editing_host(&doc, n) == Some(host);
        let selected = doc.selection().is_some_and(|sel| has(sel.focus.node));
        let down = |&n: &NodeId| doc.first_child(n).filter(|&c| !matches!(doc.tag_name(c), Some("br" | "img")));
        let first = std::iter::successors(Some(host), down).last()?;
        (has(host) && !selected).then_some((first, 0))
    });
    if let Some(at) = start.flatten() {
        write(ctx, Some((at, at)));
    }
}

/// `Range` code calls this when range `id` moved: the selection follows the
/// range associated with it, keeping its direction.
pub(crate) fn range_changed(ctx: &mut Context, id: u32) {
    let Some(Some(range)) = with_state(ctx, |s| s.selection.borrow().range.clone()) else {
        return;
    };
    let Some((rid, start, end)) = points_of(&range.into(), ctx) else {
        return;
    };
    if rid == id {
        let backward = ordered(ctx).is_some_and(|o| o.2);
        write(ctx, Some(if backward { (end, start) } else { (start, end) }));
    }
}

fn point(node: (NodeId, u32), ctx: &mut Context) -> JsResult<[JsValue; 2]> {
    Ok([wrap_node(node.0, ctx)?.into(), node.1.into()])
}

/// `get()`: `[anchorNode, anchorOffset, focusNode, focusOffset]` or `null`.
fn get(_t: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let Some((anchor, focus)) = current(ctx) else {
        return Ok(JsValue::null());
    };
    let (a, f) = (point(anchor, ctx)?, point(focus, ctx)?);
    Ok(JsArray::from_iter(a.into_iter().chain(f), ctx).into())
}

/// The (node, offset) argument pair at `i`.
fn arg_point(args: &[JsValue], i: usize, ctx: &mut Context) -> JsResult<(NodeId, u32)> {
    let node = NodeHandle::from_this(args.get(i).unwrap_or(&JsValue::undefined()))?;
    let offset = args.get(i + 1).map(|v| v.to_u32(ctx)).transpose()?.unwrap_or(0);
    Ok((node.id, offset))
}

/// `set(anchorNode, anchorOffset, focusNode, focusOffset)`: a new selection
/// (with a new range).
fn set(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let points = (arg_point(args, 0, ctx)?, arg_point(args, 2, ctx)?);
    with_state(ctx, |s| s.selection.borrow_mut().range = None);
    write(ctx, Some(points));
    Ok(JsValue::undefined())
}

/// E153-M9: `next(node, offset, forward)`: the point one character on in the editing host, or null.
fn next(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let (node, offset) = arg_point(args, 0, ctx)?;
    let forward = args.get(2).is_some_and(JsValue::to_boolean);
    let to = with_state(ctx, |s| {
        starfish_dom::editing::next_position(&s.doc.borrow(), Position { node, offset }, forward)
    });
    let Some(p) = to.flatten() else {
        return Ok(JsValue::null());
    };
    let to = point((p.node, p.offset), ctx)?;
    Ok(JsArray::from_iter(to, ctx).into())
}

fn clear(_t: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    with_state(ctx, |s| s.selection.borrow_mut().range = None);
    write(ctx, None);
    Ok(JsValue::undefined())
}

/// `add(range)`: the selection becomes `range`, forwards.
fn add(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let range = args.first().cloned().unwrap_or_default();
    if let (Some((_, start, end)), Some(object)) = (points_of(&range, ctx), range.as_object()) {
        with_state(ctx, |s| s.selection.borrow_mut().range = Some(object.clone()));
        write(ctx, Some((start, end)));
    }
    Ok(JsValue::undefined())
}

/// `range()`: the `Range` associated with the selection (`null`: none),
/// moved to where the selection is now.
fn range(_t: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let Some((start, end, _)) = ordered(ctx) else {
        with_state(ctx, |s| s.selection.borrow_mut().range = None);
        return Ok(JsValue::null());
    };
    let raw = |p: (NodeId, u32)| Some((p.0.index(), p.1));
    if let Some(Some(kept)) = with_state(ctx, |s| s.selection.borrow().range.clone()) {
        let kept = JsValue::from(kept);
        if let Some((id, s, e)) = points_of(&kept, ctx) {
            if (s, e) != (start, end) {
                set_points(ctx, id, raw(start), raw(end));
            }
            return Ok(kept);
        }
    }
    let made = super::range::new_range(ctx, start, end)?;
    with_state(ctx, |s| s.selection.borrow_mut().range = Some(made.clone()));
    Ok(made.into())
}

/// `cmp(nodeA, offsetA, nodeB, offsetB, composed)`: -1 / 0 / 1, `undefined` across trees
/// (`compare_in`).
fn cmp(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let (a, b) = (arg_point(args, 0, ctx)?, arg_point(args, 2, ctx)?);
    let composed = args.get(4).is_some_and(JsValue::to_boolean);
    let order = with_state(ctx, |s| compare_in(&s.doc.borrow(), a, b, composed)).flatten();
    Ok(order.map_or(JsValue::undefined(), |o| (o as i32).into()))
}

/// `text()`: the selected text (the stringifier).
// shortcut: the Text nodes' data as it is in the DOM, like
// `Document::selected_text`, but for `text-transform` (E237-M2); go through layout when it
// must read like the page.
fn text(_t: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let text = ordered(ctx).and_then(|(start, end, _)| {
        with_state(ctx, |s| {
            let tree = s.animated();
            let doc = s.doc.borrow();
            text_between_as(&doc, start, end, &|n, text| starfish_layout::transform_node_text(&doc, &tree, n, &text))
        })
    });
    Ok(JsString::from(text.unwrap_or_default()).into())
}

/// `index(node)`: how many siblings are before it.
fn index(_t: &JsValue, args: &[JsValue], _ctx: &mut Context) -> JsResult<JsValue> {
    let h = super::node::arg_node(args, 0)?;
    let doc = h.shared.borrow();
    let before = std::iter::successors(doc.prev_sibling(h.id), |&n| doc.prev_sibling(n));
    Ok((before.count() as u32).into())
}

/// `inDoc(node)`: whether `node` is in this realm's document.
fn in_doc(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let node = NodeHandle::from_this(args.first().unwrap_or(&JsValue::undefined()))?;
    let inside = with_state(ctx, |s| {
        std::rc::Rc::ptr_eq(&s.doc, &node.shared) && in_document(&s.doc.borrow(), node.id)
    });
    Ok((inside == Some(true)).into())
}
