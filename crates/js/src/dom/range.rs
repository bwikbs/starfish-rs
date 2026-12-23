//! E57-M3 DOM `Range`: `document.createRange()` and the boundary/contents API.
//!
//! A `Range` is not a node, so (like the E52-M2 TreeWalker) its state lives in a
//! GC-traced registry on [`DomState`] keyed by an id; the JS `Range` object
//! holds only that id. State is two boundary points `(container NodeId, offset)`.
//!
//! MVP scope (node-boundary ranges): `offset` is a child index within an element
//! container. `selectNodeContents(n)` → start `(n,0)` / end `(n, childCount)`;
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
use starfish_dom::{Document, NodeId, NodeKind}; // E101-M2: Document
use std::cmp::Ordering; // E101-M2

use super::interfaces::dom_err; // E101-M2
use super::{accessor, method, wrap_node, DomState, NodeHandle, SharedDoc};

// --- registry -------------------------------------------------------------

/// One live `Range`: two boundary points. All fields are plain data (no GC
/// objects), so the whole struct is trace-ignored.
#[derive(Trace, Finalize)]
pub(crate) struct RangeState {
    #[unsafe_ignore_trace]
    pub id: u32,
    #[unsafe_ignore_trace]
    pub start_container: u32,
    #[unsafe_ignore_trace]
    pub start_offset: u32,
    #[unsafe_ignore_trace]
    pub end_container: u32,
    #[unsafe_ignore_trace]
    pub end_offset: u32,
}

/// All live ranges + the next id to hand out.
#[derive(Trace, Finalize, Default)]
pub(crate) struct RangeRegistry {
    pub ranges: Vec<RangeState>,
    #[unsafe_ignore_trace]
    pub next_id: u32,
}

/// A snapshot of one range's boundary points.
#[derive(Clone, Copy)]
struct RangeSnap {
    start_container: u32,
    start_offset: u32,
    end_container: u32,
    end_offset: u32,
}

fn snap(ctx: &mut Context, id: u32) -> Option<RangeSnap> {
    let host = ctx.realm().host_defined();
    let state = host.get::<DomState>()?;
    let reg = state.ranges.borrow();
    reg.ranges.iter().find(|r| r.id == id).map(|r| RangeSnap {
        start_container: r.start_container,
        start_offset: r.start_offset,
        end_container: r.end_container,
        end_offset: r.end_offset,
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
    let shared = match ctx.realm().host_defined().get::<DomState>() {
        Some(s) => s.doc.clone(),
        None => return,
    };
    let host = ctx.realm().host_defined();
    let Some(state) = host.get::<DomState>() else {
        return;
    };
    let mut reg = state.ranges.borrow_mut();
    let Some(r) = reg.ranges.iter_mut().find(|r| r.id == id) else {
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
    // (root, child indices from the root down to the node, then the offset):
    // boundary points order like these paths, a prefix first.
    let path = |(node, offset): (NodeId, u32)| {
        let (mut path, mut cur) = (vec![offset], node);
        while let Some(parent) = doc.parent(cur) {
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
            out.push_str(&String::from_utf16_lossy(&units[from as usize..to as usize]));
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

/// The list of children that fall in `[start,end)` when both boundaries share
/// `container` (an element). Returns the child `NodeId`s at indices `s..e`.
fn children_in_range(shared: &SharedDoc, container: NodeId, s: u32, e: u32) -> Vec<NodeId> {
    let doc = shared.borrow();
    let kids = doc.children(container);
    let lo = (s as usize).min(kids.len());
    let hi = (e as usize).min(kids.len());
    if lo >= hi {
        return Vec::new();
    }
    kids[lo..hi].to_vec()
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
}

impl Class for Range {
    const NAME: &'static str = "Range";
    const LENGTH: usize = 0;

    // E101-M2: `new Range()` — collapsed at (document, 0).
    fn data_constructor(_t: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<Self> {
        Ok(Range { id: register(ctx)? })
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

fn r_set_start_before(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let id = range_id(this)?;
    let node = arg_node(ctx, args)?;
    let shared = dom_shared(ctx).ok_or_else(|| JsNativeError::typ().with_message("DOM not initialized"))?;
    if let Some((p, i)) = node_index_in_parent(&shared, node.id) {
        set_start(ctx, id, p.index(), i);
    }
    Ok(JsValue::undefined())
}
fn r_set_start_after(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let id = range_id(this)?;
    let node = arg_node(ctx, args)?;
    let shared = dom_shared(ctx).ok_or_else(|| JsNativeError::typ().with_message("DOM not initialized"))?;
    if let Some((p, i)) = node_index_in_parent(&shared, node.id) {
        set_start(ctx, id, p.index(), i + 1);
    }
    Ok(JsValue::undefined())
}
fn r_set_end_before(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let id = range_id(this)?;
    let node = arg_node(ctx, args)?;
    let shared = dom_shared(ctx).ok_or_else(|| JsNativeError::typ().with_message("DOM not initialized"))?;
    if let Some((p, i)) = node_index_in_parent(&shared, node.id) {
        set_end(ctx, id, p.index(), i);
    }
    Ok(JsValue::undefined())
}
fn r_set_end_after(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let id = range_id(this)?;
    let node = arg_node(ctx, args)?;
    let shared = dom_shared(ctx).ok_or_else(|| JsNativeError::typ().with_message("DOM not initialized"))?;
    if let Some((p, i)) = node_index_in_parent(&shared, node.id) {
        set_end(ctx, id, p.index(), i + 1);
    }
    Ok(JsValue::undefined())
}

/// `selectNode(n)` → start/end in `n`'s parent, bracketing `n`.
fn r_select_node(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let id = range_id(this)?;
    let node = arg_node(ctx, args)?;
    let shared = dom_shared(ctx).ok_or_else(|| JsNativeError::typ().with_message("DOM not initialized"))?;
    if let Some((p, i)) = node_index_in_parent(&shared, node.id) {
        update(ctx, id, Some((p.index(), i)), Some((p.index(), i + 1)));
    }
    Ok(JsValue::undefined())
}

/// `selectNodeContents(n)` → start `(n,0)` / end `(n, childCount)`.
fn r_select_node_contents(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let id = range_id(this)?;
    let node = arg_node(ctx, args)?;
    let shared = dom_shared(ctx).ok_or_else(|| JsNativeError::typ().with_message("DOM not initialized"))?;
    let count = shared.borrow().children(node.id).len() as u32;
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

/// The child nodes the range covers. For the common same-container case this is
/// the `[s,e)` child slice; for a cross-container range (best effort) it is the
/// children of the common ancestor that lie between the two boundaries.
fn ranged_children(shared: &SharedDoc, s: &RangeSnap) -> (NodeId, Vec<NodeId>) {
    if s.start_container == s.end_container {
        let c = NodeId::from_index(s.start_container);
        return (c, children_in_range(shared, c, s.start_offset, s.end_offset));
    }
    // Cross-container: operate on the common ancestor's children that fully span
    // the two boundary containers (best effort — MVP).
    let start = NodeId::from_index(s.start_container);
    let end = NodeId::from_index(s.end_container);
    let ca = common_ancestor(shared, start, end);
    let doc = shared.borrow();
    let kids = doc.children(ca);
    // Find the child of `ca` that contains (or is) `start`, and likewise `end`.
    let idx_for = |target: NodeId| -> Option<usize> {
        kids.iter().position(|&k| {
            let mut cur = Some(target);
            while let Some(n) = cur {
                if n == k {
                    return true;
                }
                cur = doc.parent(n);
            }
            false
        })
    };
    let lo = idx_for(start).unwrap_or(0);
    let hi = idx_for(end).map(|h| h + 1).unwrap_or(kids.len());
    let lo = lo.min(kids.len());
    let hi = hi.min(kids.len());
    if lo >= hi {
        return (ca, Vec::new());
    }
    (ca, kids[lo..hi].to_vec())
}

/// Create a detached `DocumentFragment` (E108-M5: a real one) and deep-clone
/// each ranged child into it (same document). Returns its `NodeId`. The
/// original nodes are untouched.
fn build_fragment(shared: &SharedDoc, nodes: &[NodeId]) -> NodeId {
    let mut doc = shared.borrow_mut();
    let holder = doc.create_document_fragment();
    for &n in nodes {
        let copy = doc.clone_node_deep(n);
        doc.append_child(holder, copy);
    }
    holder
}

fn r_clone_contents(this: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let id = range_id(this)?;
    let Some(s) = snap(ctx, id) else {
        return Ok(JsValue::null());
    };
    let Some(shared) = dom_shared(ctx) else {
        return Ok(JsValue::null());
    };
    let (_ca, nodes) = ranged_children(&shared, &s);
    let holder = build_fragment(&shared, &nodes);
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
        super::node::parse_fragment(&html, &doc, context)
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
    let id = range_id(this)?;
    let Some(s) = snap(ctx, id) else {
        return Ok(JsValue::null());
    };
    let Some(shared) = dom_shared(ctx) else {
        return Ok(JsValue::null());
    };
    let (ca, nodes) = ranged_children(&shared, &s);
    // E108-M5: the range collapses where the contents were.
    let at = if s.start_container == ca.index() {
        s.start_offset
    } else {
        nodes.first().and_then(|&n| node_index_in_parent(&shared, n)).map_or(s.start_offset, |(_, i)| i)
    };
    let holder = build_fragment(&shared, &nodes);
    for &n in &nodes {
        let gone = shared.borrow_mut().remove_child(ca, n).is_ok();
        if gone {
            super::observer::record_childlist(ctx, ca, Vec::new(), vec![n]); // E109-M2
        }
    }
    let point = if s.start_container == ca.index() || !nodes.is_empty() { (ca.index(), at) } else { (s.start_container, s.start_offset) };
    set_points(ctx, id, Some(point), Some(point));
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
    // Drop the code units `from..to` of `n`'s data.
    let cut = |ctx: &mut Context, n: NodeId, from: u32, to: u32| {
        let data = match shared.borrow().kind(n) {
            NodeKind::Text(t) | NodeKind::Comment(t) | NodeKind::ProcessingInstruction(_, t) => t.clone(),
            _ => return,
        };
        let mut units: Vec<u16> = data.encode_utf16().collect();
        let to = (to as usize).min(units.len());
        units.drain((from as usize).min(to)..to);
        let h = NodeHandle { shared: shared.clone(), id: n };
        super::members::write_data(ctx, &h, &String::from_utf16_lossy(&units));
    };
    // The nodes wholly inside the range whose parent is not, and the point
    // the range collapses to.
    let (remove, at) = {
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
        let up = |n| std::iter::successors(Some(n), |&n| doc.parent(n));
        let holds_end = |n| up(end.0).any(|a| a == n);
        let at = match holds_end(start.0) {
            true => start,
            false => up(start.0)
                .find(|&n| doc.parent(n).is_none_or(holds_end))
                .and_then(|reference| node_index_in_parent(&shared, reference))
                .map_or(start, |(p, i)| (p, i + 1)),
        };
        (remove, at)
    };
    if start.0 == end.0 {
        cut(ctx, start.0, start.1, end.1);
    } else {
        cut(ctx, start.0, start.1, u32::MAX);
        cut(ctx, end.0, 0, end.1);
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
    let id = register(ctx)?;
    let point = |p: (NodeId, u32)| Some((p.0.index(), p.1));
    set_points(ctx, id, point(start), point(end));
    Range::from_data(Range { id }, ctx)
}

// --- factory --------------------------------------------------------------

/// `document.createRange()` — register a collapsed range at `(document, 0)`.
pub(crate) fn create_range(_this: &JsValue, _args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let id = register(ctx)?;
    Ok(Range::from_data(Range { id }, ctx)?.into())
}

/// E101-M2 (was in `create_range`): register a collapsed range at
/// `(document, 0)`; its id.
fn register(ctx: &mut Context) -> JsResult<u32> {
    let root = {
        let shared = dom_shared(ctx)
            .ok_or_else(|| JsNativeError::typ().with_message("DOM not initialized"))?;
        let r = shared.borrow().root();
        r.index()
    };
    let host = ctx.realm().host_defined();
    let state = host
        .get::<DomState>()
        .ok_or_else(|| JsNativeError::typ().with_message("DOM not initialized"))?;
    let mut reg = state.ranges.borrow_mut();
    reg.next_id += 1;
    let id = reg.next_id;
    reg.ranges.push(RangeState {
        id,
        start_container: root,
        start_offset: 0,
        end_container: root,
        end_offset: 0,
    });
    Ok(id)
}
