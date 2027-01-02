//! E57-M3 DOM `Range`: `document.createRange()` and the boundary/contents API.
//!
//! A `Range` is not a node: its two boundary points live in the document
//! (`Document::range`, E222-M1); the JS `Range` object holds only their number.
//!
//! MVP scope (node-boundary ranges): `offset` is a child index within an element
//! container. `selectNodeContents(n)` → start `(n,0)` / end `(n, its length)`;
//! `selectNode(n)` → start/end in `n`'s parent bracketing `n`. The contents ops
//! (`cloneContents`/`extractContents`/`deleteContents`) are implemented well for
//! the common case where start and end share the SAME container at offsets
//! `[s,e)`; a cross-container range degrades to operating on the common
//! ancestor's child slice that fully spans the two boundaries (best effort).
//!
//! E101-M2: boundary points are real DOM boundary points — in a Text /
//! Comment node the offset counts UTF-16 code units — for the boundary
//! setters (validated), the ordering (`compare_points`), `toString()` and
//! `deleteContents()`; `cloneContents` / `extractContents` still work on whole
//! child nodes as described above.

use boa_engine::class::{Class, ClassBuilder};
use boa_engine::{
    Context, Finalize, JsData, JsNativeError, JsResult, JsString, JsValue, Trace,
};
use starfish_dom::{Document, NodeId, NodeKind, Position}; // E101-M2: Document
use std::cmp::Ordering; // E101-M2
use std::sync::Arc;

use super::interfaces::dom_err; // E101-M2
use super::{accessor, method, wrap_node, DomState, NodeHandle, SharedDoc};

// --- registry -------------------------------------------------------------

/// A snapshot of one range's boundary points.
#[derive(Clone, Copy)]
struct RangeSnap {
    start_container: u32,
    start_offset: u32,
    end_container: u32,
    end_offset: u32,
}

fn snap(ctx: &mut Context, id: u32) -> Option<RangeSnap> {
    let (start, end) = dom_shared(ctx)?.borrow().range(id)?;
    Some(RangeSnap {
        start_container: start.node.index(),
        start_offset: start.offset,
        end_container: end.node.index(),
        end_offset: end.offset,
    })
}

/// Update a range's start point (and, if it now lies after the end, collapse the
/// end onto the new start — matching the DOM "set start" boundary normalization).
fn set_start(ctx: &mut Context, id: u32, container: u32, offset: u32) {
    update(ctx, id, Some((container, offset)), None);
}
fn set_end(ctx: &mut Context, id: u32, container: u32, offset: u32) {
    update(ctx, id, None, Some((container, offset)));
}

/// Apply a start and/or end update, then normalize so the start is never after
/// the end (whichever boundary was *set* wins; the other collapses onto it).
fn update(ctx: &mut Context, id: u32, start: Option<(u32, u32)>, end: Option<(u32, u32)>) {
    set_points(ctx, id, start, end);
    super::selection::range_changed(ctx, id); // E101-M2: the selection follows its range
}

/// E101-M2: `update` without telling the selection (which calls this itself).
pub(crate) fn set_points(
    ctx: &mut Context,
    id: u32,
    start: Option<(u32, u32)>,
    end: Option<(u32, u32)>,
) {
    let (Some(shared), Some(mut r)) = (dom_shared(ctx), snap(ctx, id)) else {
        return;
    };
    if let Some((c, o)) = start {
        r.start_container = c;
        r.start_offset = o;
        // If start is now after end, collapse end onto start.
        if boundary_after(&shared, c, o, r.end_container, r.end_offset) {
            r.end_container = c;
            r.end_offset = o;
        }
    }
    if let Some((c, o)) = end {
        r.end_container = c;
        r.end_offset = o;
        // If end is now before start, collapse start onto end.
        if boundary_after(&shared, r.start_container, r.start_offset, c, o) {
            r.start_container = c;
            r.start_offset = o;
        }
    }
    let at = |node, offset| Position { node: NodeId::from_index(node), offset };
    let points = (at(r.start_container, r.start_offset), at(r.end_container, r.end_offset));
    shared.borrow_mut().set_range(id, points);
}

/// Is boundary point `(ac, ao)` after `(bc, bo)` in tree order — E101-M2: or
/// in another tree (DOM "set the start or end": the other end follows then)?
fn boundary_after(shared: &SharedDoc, ac: u32, ao: u32, bc: u32, bo: u32) -> bool {
    let (a, b) = ((NodeId::from_index(ac), ao), (NodeId::from_index(bc), bo));
    !matches!(
        compare_points(&shared.borrow(), a, b),
        Some(Ordering::Less | Ordering::Equal)
    )
}

/// E101-M2: the position of boundary point `a` relative to `b` (DOM §5.2);
/// `None` when their nodes are in different trees.
pub(crate) fn compare_points(
    doc: &Document,
    a: (NodeId, u32),
    b: (NodeId, u32),
) -> Option<Ordering> {
    compare_in(doc, a, b, false)
}

/// E223-M2: the same, but over the edges of shadow trees if `composed`: a selection may cross them.
pub(crate) fn compare_in(
    doc: &Document,
    a: (NodeId, u32),
    b: (NodeId, u32),
    composed: bool,
) -> Option<Ordering> {
    // (root, child indices from the root down to the node, then the offset):
    // boundary points order like these paths, a prefix first.
    let path = |(node, offset): (NodeId, u32)| {
        let (mut path, mut cur) = (vec![offset], node);
        while let Some(parent) = doc.parent(cur).filter(|_| composed || doc.shadow_mode(cur).is_none()) {
            let index = doc.children(parent).iter().position(|&c| c == cur);
            path.push(index.unwrap_or(0) as u32);
            cur = parent;
        }
        path.reverse();
        (cur, path)
    };
    let ((root_a, path_a), (root_b, path_b)) = (path(a), path(b));
    (root_a == root_b).then(|| path_a.cmp(&path_b))
}

/// E101-M2: the length of a node (DOM §4.2): code units of a Text / Comment,
/// 0 for a doctype, else the number of children.
pub(crate) fn node_length(doc: &Document, n: NodeId) -> u32 {
    match doc.kind(n) {
        NodeKind::Text(t) | NodeKind::Comment(t) | NodeKind::ProcessingInstruction(_, t) => t.encode_utf16().count() as u32,
        NodeKind::Doctype(_) => 0,
        _ => doc.children(n).len() as u32,
    }
}

/// E101-M2: the data of the Text nodes between two boundary points
/// (`start` ≤ `end`), cut at the points — `Range.toString()`.
pub(crate) fn text_between(doc: &Document, start: (NodeId, u32), end: (NodeId, u32)) -> String {
    text_between_as(doc, start, end, &|_, text| text)
}

/// E237-M2: the same, with each piece of a text node as `shown` has it.
pub(crate) fn text_between_as(
    doc: &Document,
    start: (NodeId, u32),
    end: (NodeId, u32),
    shown: &dyn Fn(NodeId, String) -> String,
) -> String {
    let mut root = start.0;
    while let Some(p) = doc.parent(root) {
        root = p;
    }
    let after = |p, q| compare_points(doc, p, q) == Some(Ordering::Greater);
    let (mut out, mut stack) = (String::new(), vec![root]);
    while let Some(n) = stack.pop() {
        stack.extend(doc.children(n).into_iter().rev());
        let NodeKind::Text(data) = doc.kind(n) else {
            continue;
        };
        let units: Vec<u16> = data.encode_utf16().collect();
        let len = units.len() as u32;
        let from = if n == start.0 { start.1.min(len) } else { 0 };
        let to = if n == end.0 { end.1.min(len) } else { len };
        let outside =
            (n != start.0 && after(start, (n, 0))) || (n != end.0 && after((n, len), end));
        if !outside && from < to {
            out.push_str(&shown(n, String::from_utf16_lossy(&units[from as usize..to as usize])));
        }
    }
    out
}

/// E101-M2: a `Range` object's id and boundary points (start, end).
pub(crate) fn points_of(
    range: &JsValue,
    ctx: &mut Context,
) -> Option<(u32, (NodeId, u32), (NodeId, u32))> {
    let id = range_id(range).ok()?;
    let s = snap(ctx, id)?;
    let node = NodeId::from_index;
    Some((id, (node(s.start_container), s.start_offset), (node(s.end_container), s.end_offset)))
}

// --- arena helpers --------------------------------------------------------

fn dom_shared(ctx: &mut Context) -> Option<SharedDoc> {
    ctx.realm().host_defined().get::<DomState>().map(|s| s.doc.clone())
}

/// Nearest common ancestor of `a` and `b` (inclusive). Falls back to the
/// document root if no other ancestor is found.
fn common_ancestor(shared: &SharedDoc, a: NodeId, b: NodeId) -> NodeId {
    let doc = shared.borrow();
    // Ancestor chain of `a` (including a itself).
    let mut chain_a = Vec::new();
    let mut cur = Some(a);
    while let Some(n) = cur {
        chain_a.push(n);
        cur = doc.parent(n);
    }
    let mut cur = Some(b);
    while let Some(n) = cur {
        if chain_a.contains(&n) {
            return n;
        }
        cur = doc.parent(n);
    }
    doc.root()
}

// --- Range class ----------------------------------------------------------

#[derive(Trace, Finalize, JsData)]
pub(crate) struct Range {
    #[unsafe_ignore_trace]
    id: u32,
    /// E223-M1: as long as this is there the document keeps its points.
    #[unsafe_ignore_trace]
    _object: Arc<()>,
}

impl Class for Range {
    const NAME: &'static str = "Range";
    const LENGTH: usize = 0;

    // E101-M2: `new Range()` — collapsed at (document, 0).
    fn data_constructor(_t: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<Self> {
        register(ctx)
    }

    fn init(class: &mut ClassBuilder<'_>) -> JsResult<()> {
        accessor(class, "startContainer", r_start_container, None);
        accessor(class, "startOffset", r_start_offset, None);
        accessor(class, "endContainer", r_end_container, None);
        accessor(class, "endOffset", r_end_offset, None);
        accessor(class, "collapsed", r_collapsed, None);
        accessor(class, "commonAncestorContainer", r_common_ancestor, None);
        method(class, "setStart", 2, r_set_start);
        method(class, "setEnd", 2, r_set_end);
        method(class, "setStartBefore", 1, r_set_start_before);
        method(class, "setStartAfter", 1, r_set_start_after);
        method(class, "setEndBefore", 1, r_set_end_before);
        method(class, "setEndAfter", 1, r_set_end_after);
        method(class, "selectNode", 1, r_select_node);
        method(class, "selectNodeContents", 1, r_select_node_contents);
        method(class, "collapse", 1, r_collapse);
        method(class, "cloneContents", 0, r_clone_contents);
        method(class, "extractContents", 0, r_extract_contents);
        method(class, "deleteContents", 0, r_delete_contents);
        method(class, "toString", 0, r_to_string);
        method(class, "cloneRange", 0, r_clone_range); // E101-M2
        method(class, "createContextualFragment", 1, r_create_contextual_fragment); // E110-M2
        Ok(())
    }
}

fn range_id(this: &JsValue) -> JsResult<u32> {
    this.as_object()
        .and_then(|o| o.downcast_ref::<Range>().map(|r| r.id))
        .ok_or_else(|| JsNativeError::typ().with_message("not a Range").into())
}

// --- accessors ------------------------------------------------------------

fn r_start_container(this: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let id = range_id(this)?;
    match snap(ctx, id) {
        Some(s) => Ok(wrap_node(NodeId::from_index(s.start_container), ctx)?.into()),
        None => Ok(JsValue::null()),
    }
}
fn r_end_container(this: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let id = range_id(this)?;
    match snap(ctx, id) {
        Some(s) => Ok(wrap_node(NodeId::from_index(s.end_container), ctx)?.into()),
        None => Ok(JsValue::null()),
    }
}
fn r_start_offset(this: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let id = range_id(this)?;
    Ok(snap(ctx, id).map(|s| s.start_offset).unwrap_or(0).into())
}
fn r_end_offset(this: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let id = range_id(this)?;
    Ok(snap(ctx, id).map(|s| s.end_offset).unwrap_or(0).into())
}
fn r_collapsed(this: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let id = range_id(this)?;
    let collapsed = snap(ctx, id)
        .map(|s| s.start_container == s.end_container && s.start_offset == s.end_offset)
        .unwrap_or(true);
    Ok(collapsed.into())
}
fn r_common_ancestor(this: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let id = range_id(this)?;
    let Some(s) = snap(ctx, id) else {
        return Ok(JsValue::null());
    };
    let Some(shared) = dom_shared(ctx) else {
        return Ok(JsValue::null());
    };
    let ca = common_ancestor(
        &shared,
        NodeId::from_index(s.start_container),
        NodeId::from_index(s.end_container),
    );
    Ok(wrap_node(ca, ctx)?.into())
}

// --- boundary setters -----------------------------------------------------

fn arg_node(ctx: &mut Context, args: &[JsValue]) -> JsResult<NodeHandle> {
    let node = NodeHandle::from_this(args.first().unwrap_or(&JsValue::undefined()))?;
    crate::frames::own(ctx, node) // E99-M3: not a node of another frame's document
}

/// E101-M2: the (node, offset) arguments of `setStart` / `setEnd`, validated
/// (DOM "set the start or end").
fn arg_point(ctx: &mut Context, args: &[JsValue]) -> JsResult<(u32, u32)> {
    let node = arg_node(ctx, args)?;
    let offset = args.get(1).map(|v| v.to_u32(ctx)).transpose()?.unwrap_or(0);
    let (doctype, len) = {
        let doc = node.shared.borrow();
        (matches!(doc.kind(node.id), NodeKind::Doctype(_)), node_length(&doc, node.id))
    };
    if doctype {
        return Err(dom_err(ctx, "InvalidNodeTypeError", "The node is a doctype."));
    }
    if offset > len {
        let message = "The offset is greater than the node's length.";
        return Err(dom_err(ctx, "IndexSizeError", message));
    }
    Ok((node.id.index(), offset))
}

fn r_set_start(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let id = range_id(this)?;
    let (node, offset) = arg_point(ctx, args)?;
    set_start(ctx, id, node, offset);
    Ok(JsValue::undefined())
}
fn r_set_end(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let id = range_id(this)?;
    let (node, offset) = arg_point(ctx, args)?;
    set_end(ctx, id, node, offset);
    Ok(JsValue::undefined())
}

/// Index of `node` among its parent's children, plus the parent id.
fn node_index_in_parent(shared: &SharedDoc, node: NodeId) -> Option<(NodeId, u32)> {
    let doc = shared.borrow();
    let parent = doc.parent(node)?;
    let idx = doc.children(parent).iter().position(|&c| c == node)? as u32;
    Some((parent, idx))
}

/// E223-M2: `node_index_in_parent` of an argument, which must have a parent.
fn place(ctx: &mut Context, node: &NodeHandle) -> JsResult<(NodeId, u32)> {
    let at = node_index_in_parent(&node.shared, node.id);
    at.ok_or_else(|| dom_err(ctx, "InvalidNodeTypeError", "The node has no parent."))
}

fn r_set_start_before(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let id = range_id(this)?;
    let node = arg_node(ctx, args)?;
    let (p, i) = place(ctx, &node)?;
    set_start(ctx, id, p.index(), i);
    Ok(JsValue::undefined())
}
fn r_set_start_after(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let id = range_id(this)?;
    let node = arg_node(ctx, args)?;
    let (p, i) = place(ctx, &node)?;
    set_start(ctx, id, p.index(), i + 1);
    Ok(JsValue::undefined())
}
fn r_set_end_before(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let id = range_id(this)?;
    let node = arg_node(ctx, args)?;
    let (p, i) = place(ctx, &node)?;
    set_end(ctx, id, p.index(), i);
    Ok(JsValue::undefined())
}
fn r_set_end_after(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let id = range_id(this)?;
    let node = arg_node(ctx, args)?;
    let (p, i) = place(ctx, &node)?;
    set_end(ctx, id, p.index(), i + 1);
    Ok(JsValue::undefined())
}

/// `selectNode(n)` → start/end in `n`'s parent, bracketing `n`.
fn r_select_node(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let id = range_id(this)?;
    let node = arg_node(ctx, args)?;
    let (p, i) = place(ctx, &node)?;
    update(ctx, id, Some((p.index(), i)), Some((p.index(), i + 1)));
    Ok(JsValue::undefined())
}

/// `selectNodeContents(n)` → start `(n,0)` / end `(n, its length)`.
fn r_select_node_contents(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let id = range_id(this)?;
    let node = arg_node(ctx, args)?;
    let shared = dom_shared(ctx).ok_or_else(|| JsNativeError::typ().with_message("DOM not initialized"))?;
    if matches!(shared.borrow().kind(node.id), NodeKind::Doctype(_)) {
        return Err(dom_err(ctx, "InvalidNodeTypeError", "The node is a doctype."));
    }
    let count = node_length(&shared.borrow(), node.id);
    update(ctx, id, Some((node.id.index(), 0)), Some((node.id.index(), count)));
    Ok(JsValue::undefined())
}

/// `collapse(toStart)` — collapse both boundaries onto one end.
fn r_collapse(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let id = range_id(this)?;
    let Some(s) = snap(ctx, id) else {
        return Ok(JsValue::undefined());
    };
    let to_start = args.first().map(|v| v.to_boolean()).unwrap_or(false);
    if to_start {
        set_end(ctx, id, s.start_container, s.start_offset);
    } else {
        set_start(ctx, id, s.end_container, s.end_offset);
    }
    Ok(JsValue::undefined())
}

// --- contents -------------------------------------------------------------

/// E157-M4: a fragment of what is in the range (DOM §5.5 "clone the contents" and, with
/// `take`, "extract"): what is partly in it is cloned with the part.
fn contents(ctx: &mut Context, shared: &SharedDoc, start: Point, end: Point, take: bool) -> JsResult<NodeId> {
    let holder = shared.borrow_mut().create_document_fragment();
    let mut todo = vec![(start, end, holder)];
    while let Some((start, end, into)) = todo.pop() {
        if start == end {
            continue;
        }
        let common = common_ancestor(shared, start.0, end.0);
        if start.0 == end.0 && chars(shared, common).is_some() {
            part(ctx, shared, common, start.1, end.1, into, take);
            continue;
        }
        let (first, inside, last) = {
            let doc = shared.borrow();
            // The child of `common` that `n` is in; none when it is `common`.
            let child = |n: NodeId| std::iter::successors(Some(n), |&n| doc.parent(n)).find(|&n| doc.parent(n) == Some(common));
            let child = |n: NodeId| (n != common).then(|| child(n)).flatten();
            let (first, last) = (child(start.0), child(end.0));
            let kids = doc.children(common);
            let at = |n: NodeId| kids.iter().position(|&k| k == n);
            let from = first.map_or(Some(start.1 as usize), |f| at(f).map(|i| i + 1)).unwrap_or(0);
            let to = last.map_or(Some(end.1 as usize), at).unwrap_or(kids.len());
            let inside = kids.get(from..to).unwrap_or_default().to_vec();
            if inside.iter().any(|&n| matches!(doc.kind(n), NodeKind::Doctype(_))) {
                drop(doc);
                return Err(dom_err(ctx, "HierarchyRequestError", "There is a doctype in the range."));
            }
            (first, inside, last)
        };
        let mut edge = |ctx: &mut Context, n: NodeId, from: Point, to: Point| {
            if chars(shared, n).is_some() {
                return part(ctx, shared, n, from.1, to.1, into, take);
            }
            let copy = copy(ctx, shared, n, false, into);
            todo.push((from, to, copy));
        };
        if let Some(n) = first {
            let len = node_length(&shared.borrow(), n);
            edge(ctx, n, start, (n, len));
        }
        for n in inside {
            if take {
                let _ = shared.borrow_mut().remove_child(common, n);
                super::observer::record_childlist(ctx, common, Vec::new(), vec![n]); // E109-M2
                shared.borrow_mut().append_child(into, n);
            } else {
                copy(ctx, shared, n, true, into);
            }
        }
        if let Some(n) = last {
            edge(ctx, n, (n, 0), end);
        }
    }
    Ok(holder)
}

type Point = (NodeId, u32);

/// The data of a Text, comment or processing instruction.
fn chars(shared: &SharedDoc, n: NodeId) -> Option<Vec<u16>> {
    match shared.borrow().kind(n) {
        NodeKind::Text(t) | NodeKind::Comment(t) | NodeKind::ProcessingInstruction(_, t) => Some(t.encode_utf16().collect()),
        _ => None,
    }
}

/// A clone of `n`, the last child of `into`.
fn copy(ctx: &mut Context, shared: &SharedDoc, n: NodeId, deep: bool, into: NodeId) -> NodeId {
    let new = {
        let mut doc = shared.borrow_mut();
        let new = if deep { doc.clone_node_deep(n) } else { doc.clone_node_shallow(n) };
        doc.append_child(into, new);
        new
    };
    super::script::cloned(ctx, shared, n, new);
    super::custom_elements::react_cloned(ctx, new, Some(n));
    new
}

/// The code units `from..to` of the data of `n` in a clone in `into`; `take`: and no
/// longer in `n`.
fn part(ctx: &mut Context, shared: &SharedDoc, n: NodeId, from: u32, to: u32, into: NodeId, take: bool) {
    let units = chars(shared, n).unwrap_or_default();
    let to = (to as usize).min(units.len());
    let from = (from as usize).min(to);
    let new = copy(ctx, shared, n, false, into);
    shared.borrow_mut().set_character_data(new, &String::from_utf16_lossy(&units[from..to]));
    if take {
        cut(ctx, shared, n, from as u32, to as u32);
    }
}

/// Drop the code units `from..to` of `n`'s data.
fn cut(ctx: &mut Context, shared: &SharedDoc, n: NodeId, from: u32, to: u32) {
    if chars(shared, n).is_some() {
        let h = NodeHandle { shared: shared.clone(), id: n };
        super::members::replace_units(ctx, &h, from, to.saturating_sub(from), &[]);
    }
}

/// Where a range is once its contents are gone.
fn emptied(shared: &SharedDoc, start: Point, end: Point) -> Point {
    let doc = shared.borrow();
    let up = |n| std::iter::successors(Some(n), |&n| doc.parent(n));
    let holds_end = |n| up(end.0).any(|a| a == n);
    match holds_end(start.0) {
        true => start,
        false => up(start.0)
            .find(|&n| doc.parent(n).is_none_or(holds_end))
            .and_then(|reference| node_index_in_parent(shared, reference))
            .map_or(start, |(p, i)| (p, i + 1)),
    }
}

fn r_clone_contents(this: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let (Some((_, start, end)), Some(shared)) = (points_of(this, ctx), dom_shared(ctx)) else {
        return Ok(JsValue::null());
    };
    let holder = contents(ctx, &shared, start, end, false)?;
    Ok(wrap_node(holder, ctx)?.into())
}

/// E110-M2: `range.createContextualFragment(html)`: `html` parsed in the
/// context of the range's start element (`<body>` for none or `<html>`); its
/// scripts run once the fragment is inserted.
fn r_create_contextual_fragment(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let id = range_id(this)?;
    if args.is_empty() {
        return Err(JsNativeError::typ().with_message("createContextualFragment: 1 argument required").into());
    }
    let html = super::node::arg_str(args, 0, ctx)?;
    let (Some(s), Some(shared)) = (snap(ctx, id), dom_shared(ctx)) else {
        return Ok(JsValue::null());
    };
    let start = NodeId::from_index(s.start_container);
    let (frag, roots) = {
        let doc = shared.borrow();
        let element = |n: NodeId| doc.tag_name(n).is_some().then_some(n);
        let context = element(start)
            .or_else(|| doc.parent(start).and_then(element))
            .filter(|&e| doc.tag_name(e) != Some("html"))
            .or_else(|| super::node::find_body(&doc))
            .unwrap_or(start);
        super::node::parse_fragment(&html, &doc, context, false)
    };
    let (holder, scripts) = {
        let mut doc = shared.borrow_mut();
        let holder = doc.create_document_fragment();
        for r in roots {
            let n = doc.import_subtree(&frag, r);
            doc.append_child(holder, n);
        }
        let mut scripts = Vec::new();
        let mut stack = doc.children(holder);
        while let Some(n) = stack.pop() {
            scripts.push(n);
            stack.extend(doc.children(n));
        }
        (holder, scripts)
    };
    for n in scripts {
        super::script::created(ctx, &shared.borrow(), n);
    }
    super::custom_elements::react_parsed(ctx, &[holder]);
    Ok(wrap_node(holder, ctx)?.into())
}

fn r_extract_contents(this: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let (Some((id, start, end)), Some(shared)) = (points_of(this, ctx), dom_shared(ctx)) else {
        return Ok(JsValue::null());
    };
    let at = emptied(&shared, start, end);
    let holder = contents(ctx, &shared, start, end, true)?;
    update(ctx, id, Some((at.0.index(), at.1)), Some((at.0.index(), at.1)));
    Ok(wrap_node(holder, ctx)?.into())
}

// E101-M2: DOM §5.4 "delete contents" — the Text nodes at the ends are cut
// at the boundary offsets, the nodes wholly inside are removed.
fn r_delete_contents(this: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let (Some((id, start, end)), Some(shared)) = (points_of(this, ctx), dom_shared(ctx)) else {
        return Ok(JsValue::undefined());
    };
    if start == end {
        return Ok(JsValue::undefined());
    }
    // The nodes wholly inside the range whose parent is not.
    let remove = {
        let doc = shared.borrow();
        let inside = |n: NodeId| {
            compare_points(&doc, (n, 0), start) == Some(Ordering::Greater)
                && compare_points(&doc, (n, node_length(&doc, n)), end) == Some(Ordering::Less)
        };
        let (mut remove, mut stack) = (Vec::new(), vec![common_ancestor(&shared, start.0, end.0)]);
        while let Some(n) = stack.pop() {
            match inside(n) {
                true => remove.push(n),
                false => stack.extend(doc.children(n).into_iter().rev()),
            }
        }
        remove
    };
    let at = emptied(&shared, start, end);
    if start.0 == end.0 {
        cut(ctx, &shared, start.0, start.1, end.1);
    } else {
        cut(ctx, &shared, start.0, start.1, u32::MAX);
        cut(ctx, &shared, end.0, 0, end.1);
    }
    for n in remove {
        let parent = shared.borrow().parent(n);
        if let Some(p) = parent {
            let _ = shared.borrow_mut().remove_child(p, n);
            super::observer::record_childlist(ctx, p, Vec::new(), vec![n]); // E109-M2
        }
    }
    update(ctx, id, Some((at.0.index(), at.1)), Some((at.0.index(), at.1)));
    Ok(JsValue::undefined())
}

/// `toString()` — E101-M2: the data of the Text nodes in the range, cut at
/// the boundary offsets.
fn r_to_string(this: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let text = match (points_of(this, ctx), dom_shared(ctx)) {
        (Some((_, start, end)), Some(shared)) => text_between(&shared.borrow(), start, end),
        _ => String::new(),
    };
    Ok(JsString::from(text).into())
}

/// E101-M2: `cloneRange()`.
fn r_clone_range(this: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    match points_of(this, ctx) {
        Some((_, start, end)) => Ok(new_range(ctx, start, end)?.into()),
        None => Ok(JsValue::null()),
    }
}

/// E101-M2: a new `Range` object from `start` to `end`.
pub(crate) fn new_range(
    ctx: &mut Context,
    start: (NodeId, u32),
    end: (NodeId, u32),
) -> JsResult<boa_engine::JsObject> {
    let range = register(ctx)?;
    let point = |p: (NodeId, u32)| Some((p.0.index(), p.1));
    set_points(ctx, range.id, point(start), point(end));
    Range::from_data(range, ctx)
}

// --- factory --------------------------------------------------------------

/// `document.createRange()`: a collapsed range at `(document, 0)`.
pub(crate) fn create_range(this: &JsValue, _args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let document = NodeHandle::from_this(this)?.id; // (E223-M2: one a script made, maybe.)
    Ok(new_range(ctx, (document, 0), (document, 0))?.into())
}

/// E101-M2 (was in `create_range`): register a collapsed range at
/// `(document, 0)`.
fn register(ctx: &mut Context) -> JsResult<Range> {
    let shared = dom_shared(ctx).ok_or_else(|| JsNativeError::typ().with_message("DOM not initialized"))?;
    let object = Arc::new(());
    let id = shared.borrow_mut().add_range(&object);
    Ok(Range { id, _object: object })
}

#[cfg(test)]
mod e157_tests {
    /// Console output of `js` run in a small page (asserting no script errors).
    fn one(js: &str) -> String {
        let html = format!("<body><div id=e><p><span id=s><i>new</i></span></p><p>two</p></div><script>{js}</script>");
        let mut doc = starfish_html::parse(&html);
        let base = starfish_net::Url::parse("file:///x/index.html").unwrap();
        let sheets = std::rc::Rc::new(Vec::new());
        let out = crate::run_scripts(&mut doc, &base, &starfish_net::LocalLoader, sheets, 800.0);
        assert!(out.errors.is_empty(), "script errors: {:?}", out.errors);
        out.console.iter().map(|m| m.text.clone()).collect::<Vec<_>>().join("|")
    }

    #[test]
    fn contents_hold_the_parts_that_are_in_the_range() {
        assert_eq!(
            one("const T = s.firstChild.firstChild, two = e.lastChild.firstChild, r = new Range();\
                 const show = (f) => { const d = document.createElement('x'); d.append(r[f]()); return d.innerHTML };\
                 r.setStart(s, 0); r.setEnd(T, 0); console.log(show('cloneContents'));\
                 r.setStart(T, 1); r.setEnd(two, 1); console.log(show('cloneContents'));\
                 r.setStart(e, 0); r.setEnd(two, 1); const p = e.firstChild, f = r.extractContents();\
                 console.log(f.firstChild === p, f.lastChild.outerHTML, e.innerHTML, r.collapsed, r.startOffset);\
                 r.selectNodeContents(two); console.log(r.endOffset)"),
            "<i></i>|<p><span id=\"s\"><i>ew</i></span></p><p>t</p>|true <p>t</p> <p>wo</p> true 0|2"
        );
    }

    #[test]
    fn ranges_follow_the_document() {
        // E223-M1: by `show`, where the range is.
        assert_eq!(
            one("const d = document.implementation.createHTMLDocument(''), r = d.createRange();\
                 console.log(r.startContainer === d); r.selectNode(d.body); console.log(r.startContainer === d.documentElement);\
                 try { r.selectNode(d) } catch (e) { console.log(e.name) }"),
            "true|true|InvalidNodeTypeError"
        );
        let after = |js: &str| one(&format!(
            "const P = e.firstChild, two = e.lastChild, T = two.firstChild, r = new Range();\
             const name = (n) => n.id || n.data || n.nodeName;\
             const show = () => console.log(name(r.startContainer), r.startOffset, name(r.endContainer), r.endOffset);\
             {js}; show()"
        ));
        // Removed and inserted around it, and it with what it is in.
        assert_eq!(after("r.setStart(e, 1); r.setEnd(e, 2); P.remove()"), "e 0 e 1");
        assert_eq!(after("r.setStart(e, 1); r.setEnd(e, 2); e.prepend('a', 'b')"), "e 3 e 4");
        assert_eq!(after("r.setStart(s, 1); r.setEnd(T, 2); P.remove()"), "e 0 two 2");
        assert_eq!(after("r.selectNodeContents(T); e.textContent = ''"), "e 0 e 0");
        // Data.
        assert_eq!(after("r.setStart(T, 1); r.setEnd(T, 3); T.insertData(1, 'xy')"), "txywo 1 txywo 5");
        assert_eq!(after("r.setStart(T, 1); r.setEnd(T, 3); T.deleteData(0, 2)"), "o 0 o 1");
        assert_eq!(after("r.setStart(T, 1); r.setEnd(T, 3); T.data = 'four'"), "four 0 four 0");
        // Split, and put together again.
        assert_eq!(after("r.setStart(T, 1); r.setEnd(T, 3); T.splitText(2)"), "tw 1 o 1");
        assert_eq!(after("r.setStart(T, 1); r.setEnd(T, 3); T.splitText(2); r.setStart(two, 1); two.normalize()"), "two 2 two 3");
        // The selection, too.
        assert_eq!(one("getSelection().collapse(e, 2); e.firstChild.remove(); console.log(getSelection().anchorOffset)"), "1");
        // A shadow tree is another tree, which a selection may go into.
        assert_eq!(
            one("const h = document.createElement('div'), r = new Range(); e.append(h);\
                 const t = h.attachShadow({ mode: 'open' }).appendChild(document.createTextNode('abc'));\
                 r.selectNode(e); getSelection().setBaseAndExtent(t, 2, e, 0);\
                 console.log(r.intersectsNode(h), r.intersectsNode(t), getSelection().direction)"),
            "true false backward"
        );
    }

    #[test]
    fn static_ranges() {
        assert_eq!(
            one("const r = new StaticRange({ startContainer: s, startOffset: 7, endContainer: s, endOffset: 7 });\
                 console.log(r.startOffset, r.collapsed, r instanceof AbstractRange, new Range() instanceof AbstractRange);\
                 try { new StaticRange({ startContainer: s }) } catch (e) { console.log(e.message) }\
                 console.log(new InputEvent('beforeinput').getTargetRanges().length)"),
            "7 true true true|The member 'startOffset' is required|0"
        );
    }
}
