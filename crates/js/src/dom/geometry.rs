//! E19-M2 layout-geometry JS APIs: `getBoundingClientRect` (`view.js`), `offsetWidth`/
//! `offsetHeight`/`offsetTop`/`offsetLeft`/`offsetParent`, `clientWidth`/
//! `clientHeight`, `scrollWidth`/`scrollHeight`. Each lays out the CURRENT DOM
//! on demand (memoized by the DOM mutation version, like `getComputedStyle`'s
//! styled-tree cache) and reads the queried element's box geometry off the
//! result.
//!
//! The `js` crate cannot reach paint's font database (paint depends on `js`):
//! paint hands it over with [`set_text_measurer`]. Without one, text is
//! 0.5×font_size per char ([`DefaultMeasurer`]).
//! Images have the size `resource.rs` found when they loaded.

use std::cell::RefCell;
use std::rc::Rc;

use boa_engine::{Context, JsNativeError, JsResult, JsValue};
use starfish_dom::{Document, NodeId};
use starfish_layout::{
    layout, BoxKind, BoxStyleRef, DefaultMeasurer, LayoutBox, Rect, TextMeasurer,
};
use starfish_style::{style_tree_vp, Overflow, Position, StyledTree, Visibility};

use super::{wrap_opt, DomState, NodeHandle};

thread_local! {
    static MEASURER: RefCell<Option<Rc<dyn TextMeasurer>>> = const { RefCell::new(None) };
}

/// E105-M3c: what documents whose scripts start from now on measure text with
/// (per thread; a later call replaces it).
pub fn set_text_measurer(m: Rc<dyn TextMeasurer>) {
    MEASURER.with(|c| c.replace(Some(m)));
}

pub(super) fn text_measurer() -> Rc<dyn TextMeasurer> {
    MEASURER.with(|c| c.borrow().clone()).unwrap_or_else(|| Rc::new(DefaultMeasurer))
}

// Test-only: counts full layout rebuilds; a cache hit does not bump it. Mirrors
// `computed::STYLE_TREE_REBUILDS`.
#[cfg(test)]
thread_local! {
    pub(crate) static LAYOUT_REBUILDS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// Run `f` against the current layout box tree, rebuilding (and caching) it only
/// when the DOM changed since the cached build. The rebuild is a READ-ONLY pass
/// (no `Document` mutator) so it never bumps `mutation_version`; the post-script
/// render therefore sees the identical DOM (byte-identical output).
fn with_layout<R>(ctx: &mut Context, f: impl FnOnce(&LayoutBox) -> R) -> JsResult<R> {
    with_tree(ctx, |root, _| f(root))
}

/// `with_layout`, with the styles of the boxes.
fn with_tree<R>(ctx: &mut Context, f: impl FnOnce(&LayoutBox, &StyledTree) -> R) -> JsResult<R> {
    let host = ctx.realm().host_defined();
    let state = host
        .get::<DomState>()
        .ok_or_else(|| JsNativeError::typ().with_message("DOM not initialized"))?;
    let cur_ver = state.doc.borrow().mutation_version();
    {
        let mut cache = state.layout_cache.borrow_mut();
        let stale = !matches!(&*cache, Some((v, _, _)) if *v == cur_ver);
        if stale {
            let vp = state.viewport.get();
            let (styled, root) = {
                let doc = state.doc.borrow();
                let styled = style_tree_vp(&doc, &state.sheets(), vp);
                let root = layout(
                    &doc,
                    &styled,
                    vp.width,
                    &**state.measurer.borrow(),
                    &super::resource::Images(state), // E108-M4
                );
                (styled, root)
            };
            #[cfg(test)]
            LAYOUT_REBUILDS.with(|c| c.set(c.get() + 1));
            *cache = Some((cur_ver, styled, root));
        }
    }
    let cache = state.layout_cache.borrow();
    let (_, styled, root) = cache.as_ref().expect("cache filled above");
    Ok(f(root, styled))
}

/// First box (pre-order, excluding `LineBox` wrappers, which borrow the
/// container's style ref) backing DOM node `id`, returning its border box.
fn border_rect_of(root: &LayoutBox, id: starfish_dom::NodeId) -> Option<Rect> {
    box_for(root, id).map(|b| b.dimensions().border_box())
}

/// As [`border_rect_of`] but returns the padding box (content + padding).
fn padding_rect_of(root: &LayoutBox, id: starfish_dom::NodeId) -> Option<Rect> {
    box_for(root, id).map(|b| b.dimensions().padding_box())
}

/// First layout box whose style ref is `id` (pre-order, excluding `LineBox`).
fn box_for(b: &LayoutBox, id: starfish_dom::NodeId) -> Option<&LayoutBox> {
    if b.style.node() == id && b.kind() != BoxKind::LineBox {
        return Some(b);
    }
    for c in b.children() {
        if let Some(found) = box_for(c, id) {
            return Some(found);
        }
    }
    None
}

/// The `NodeHandle` of `this`, or a `TypeError`.
fn this_node(this: &JsValue) -> JsResult<NodeHandle> {
    NodeHandle::from_this(this)
}

/// E108-M1: the rendered size of an `<img>`'s content, if it has a box.
pub(crate) fn content_size(ctx: &mut Context, id: NodeId) -> JsResult<Option<(f32, f32)>> {
    with_layout(ctx, |root| {
        box_for(root, id).map(|b| (b.dimensions().content.width, b.dimensions().content.height))
    })
}

/// Round a layout f32 to the integer pixel value the layout-geometry props
/// expose (CSSOM returns integers for `offset*`/`client*`/`scroll*`).
fn round_px(n: f32) -> i64 {
    n.round() as i64
}

pub(crate) fn get_offset_width(
    this: &JsValue,
    _args: &[JsValue],
    ctx: &mut Context,
) -> JsResult<JsValue> {
    let id = this_node(this)?.id;
    let v = with_layout(ctx, |root| {
        border_rect_of(root, id).map_or(0, |r| round_px(r.width))
    })?;
    Ok(JsValue::from(v))
}

pub(crate) fn get_offset_height(
    this: &JsValue,
    _args: &[JsValue],
    ctx: &mut Context,
) -> JsResult<JsValue> {
    let id = this_node(this)?.id;
    let v = with_layout(ctx, |root| {
        border_rect_of(root, id).map_or(0, |r| round_px(r.height))
    })?;
    Ok(JsValue::from(v))
}

pub(crate) fn get_offset_top(
    this: &JsValue,
    _args: &[JsValue],
    ctx: &mut Context,
) -> JsResult<JsValue> {
    let id = this_node(this)?.id;
    Ok(round_px(offsets(ctx, id)?.1).into())
}

pub(crate) fn get_offset_left(
    this: &JsValue,
    _args: &[JsValue],
    ctx: &mut Context,
) -> JsResult<JsValue> {
    let id = this_node(this)?.id;
    Ok(round_px(offsets(ctx, id)?.0).into())
}

pub(crate) fn get_client_width(
    this: &JsValue,
    _args: &[JsValue],
    ctx: &mut Context,
) -> JsResult<JsValue> {
    let id = this_node(this)?.id;
    if let Some(window) = window_of(ctx, id) {
        return Ok(round_px(window.0).into());
    }
    let v = with_layout(ctx, |root| {
        padding_rect_of(root, id).map_or(0, |r| round_px(r.width))
    })?;
    Ok(JsValue::from(v))
}

pub(crate) fn get_client_height(
    this: &JsValue,
    _args: &[JsValue],
    ctx: &mut Context,
) -> JsResult<JsValue> {
    let id = this_node(this)?.id;
    if let Some(window) = window_of(ctx, id) {
        return Ok(round_px(window.1).into());
    }
    let v = with_layout(ctx, |root| {
        padding_rect_of(root, id).map_or(0, |r| round_px(r.height))
    })?;
    Ok(JsValue::from(v))
}

pub(crate) fn get_scroll_width(
    this: &JsValue,
    _args: &[JsValue],
    ctx: &mut Context,
) -> JsResult<JsValue> {
    let id = this_node(this)?.id;
    Ok(round_px(scroll_size(ctx, id)?.0).into())
}

pub(crate) fn get_scroll_height(
    this: &JsValue,
    _args: &[JsValue],
    ctx: &mut Context,
) -> JsResult<JsValue> {
    let id = this_node(this)?.id;
    Ok(round_px(scroll_size(ctx, id)?.1).into())
}

// --- E105-M3b: the geometry behind `view.js` ---

/// `scrollWidth` / `scrollHeight`; the root element's are the page's.
fn scroll_size(ctx: &mut Context, id: NodeId) -> JsResult<(f32, f32)> {
    if is_root(ctx, id) {
        return page_extent(ctx);
    }
    with_layout(ctx, |root| box_for(root, id).map_or((0.0, 0.0), LayoutBox::scroll_extent))
}

/// The size of the window, `id` being the root element (whose `client*` and
/// `scroll*` are the window's).
fn window_of(ctx: &Context, id: NodeId) -> Option<(f32, f32)> {
    let vp = ctx.realm().host_defined().get::<DomState>()?.viewport.get();
    is_root(ctx, id).then_some((vp.width, vp.height))
}

fn is_root(ctx: &Context, id: NodeId) -> bool {
    let host = ctx.realm().host_defined();
    let Some(state) = host.get::<DomState>() else {
        return false;
    };
    let doc = state.doc.borrow();
    doc.parent(id) == Some(doc.root()) && doc.tag_name(id).is_some()
}

/// The size of what the window scrolls over: the page, at least the window.
pub(crate) fn page_extent(ctx: &mut Context) -> JsResult<(f32, f32)> {
    fn reach(b: &LayoutBox, styled: &StyledTree, out: &mut (f32, f32)) {
        let r = b.dimensions().border_box();
        *out = (out.0.max(r.x + r.width), out.1.max(r.y + r.height));
        if b.style(styled).is_none_or(|s| s.overflow == Overflow::Visible) {
            b.children().iter().for_each(|c| reach(c, styled, out));
        }
    }
    let vp = ctx.realm().host_defined().get::<DomState>().map(|s| s.viewport.get());
    let vp = vp.unwrap_or(800.0.into());
    with_tree(ctx, |root, styled| {
        let margin = root.dimensions().margin_box();
        let mut out = (vp.width, vp.height.max(margin.y + margin.height));
        // The root's `overflow` is the window's.
        root.children().iter().for_each(|c| reach(c, styled, &mut out));
        out
    })
}

/// Can scripts scroll `id`? With `clips`: does it cut off what is outside?
pub(crate) fn is_scroller(ctx: &mut Context, id: NodeId, clips: bool) -> JsResult<bool> {
    with_tree(ctx, |root, styled| {
        let Some(b) = box_for(root, id) else {
            return false;
        };
        let overflow = b.style(styled).map_or(Overflow::Visible, |s| s.overflow);
        if clips {
            return overflow != Overflow::Visible;
        }
        let pad = b.dimensions().padding_box();
        let (w, h) = b.scroll_extent();
        !matches!(overflow, Overflow::Visible | Overflow::Clip) && (w > pad.width || h > pad.height)
    })
}

/// Scroll the element `id` to `to`, as far as it goes. Returns whether that
/// moved it.
pub(crate) fn scroll_to(ctx: &mut Context, id: NodeId, to: (f32, f32)) -> JsResult<bool> {
    let max = with_tree(ctx, |root, styled| {
        let b = box_for(root, id)?;
        let pad = b.dimensions().padding_box();
        let (w, h) = b.scroll_extent();
        let scrolls = !matches!(b.style(styled)?.overflow, Overflow::Visible | Overflow::Clip);
        scrolls.then_some((w - pad.width, h - pad.height))
    })?;
    let Some(max) = max else {
        return Ok(false);
    };
    let to = (to.0.min(max.0).max(0.0), to.1.min(max.1).max(0.0));
    let host = ctx.realm().host_defined();
    let Some(state) = host.get::<DomState>() else {
        return Ok(false);
    };
    let mut doc = state.doc.borrow_mut();
    if doc.scroll_offset(id) == to {
        return Ok(false);
    }
    let old = doc.mutation_version();
    doc.set_scroll_offset(id, to.0, to.1);
    // Styles and boxes do not depend on it.
    let now = doc.mutation_version();
    if let Some(c) = state.styled_cache.borrow_mut().as_mut().filter(|c| c.0 == old) {
        c.0 = now;
    }
    if let Some(c) = state.layout_cache.borrow_mut().as_mut().filter(|c| c.0 == old) {
        c.0 = now;
    }
    Ok(true)
}

/// The "border" / "padding" / "content" box of `id` in the window: where the
/// window and the scrollers around it have moved it.
// shortcut: no transforms, and `position: fixed` boxes move with the page (as
// the shell paints them); apply them when scripts measure such elements.
pub(crate) fn client_box(ctx: &mut Context, id: NodeId, which: &str) -> JsResult<Option<Rect>> {
    let rect = with_layout(ctx, |root| {
        let d = box_for(root, id)?.dimensions();
        Some(match which {
            "content" => d.content_box(),
            "padding" => d.padding_box(),
            _ => d.border_box(),
        })
    })?;
    let host = ctx.realm().host_defined();
    let (Some(mut rect), Some(state)) = (rect, host.get::<DomState>()) else {
        return Ok(None);
    };
    let (x, y) = state.view.scroll.get();
    (rect.x, rect.y) = (rect.x - x, rect.y - y);
    let doc = state.doc.borrow();
    let mut up = doc.parent(id);
    while let Some(n) = up {
        let (x, y) = doc.scroll_offset(n);
        (rect.x, rect.y) = (rect.x - x, rect.y - y);
        up = doc.parent(n);
    }
    Ok(Some(rect))
}

/// The elements with a box at the point `at` of the window, the last painted
/// first; the root element is everywhere.
// shortcut: painted in tree order — no `z-index`, transforms, rounded corners
// or `pointer-events: none`; take them from the display list when a page
// misses its target.
pub(crate) fn elements_at(ctx: &mut Context, at: (f32, f32)) -> JsResult<Vec<NodeId>> {
    let shared = super::doc_state_shared(ctx)?;
    let window = |s: &DomState| (s.viewport.get(), s.view.scroll.get());
    let Some((vp, scroll)) = ctx.realm().host_defined().get::<DomState>().map(window) else {
        return Ok(Vec::new());
    };
    if at.0 < 0.0 || at.1 < 0.0 || at.0 >= vp.width || at.1 >= vp.height {
        return Ok(Vec::new());
    }
    fn walk(
        b: &LayoutBox,
        at: (f32, f32),
        doc: &Document,
        styled: &StyledTree,
        out: &mut Vec<NodeId>,
    ) {
        let inside = |r: Rect| at.0 >= r.x && at.0 < r.x + r.width && at.1 >= r.y && at.1 < r.y + r.height;
        let id = b.style.node();
        let own = matches!(b.style, BoxStyleRef::Node(_)) && doc.tag_name(id).is_some();
        let seen = b.style(styled).is_some_and(|s| s.visibility == Visibility::Visible);
        if own && seen && inside(b.dimensions().border_box()) {
            out.push(id);
        }
        let mut at = at;
        if b.style(styled).is_some_and(|s| s.overflow != Overflow::Visible) && b.kind() != BoxKind::LineBox {
            if !inside(b.dimensions().padding_box()) {
                return;
            }
            let (x, y) = doc.scroll_offset(id);
            at = (at.0 + x, at.1 + y);
        }
        b.children().iter().for_each(|c| walk(c, at, doc, styled, out));
    }
    let at = (at.0 + scroll.0, at.1 + scroll.1);
    let mut out = with_tree(ctx, |root, styled| {
        let mut out = vec![root.style.node()];
        walk(root, at, &shared.borrow(), styled, &mut out);
        out
    })?;
    out.reverse();
    let mut seen = std::collections::HashSet::new();
    out.retain(|n| seen.insert(*n));
    Ok(out)
}

/// `offsetLeft` / `offsetTop`: the border box from the padding edge of the
/// `offsetParent` (E105-M3b; from the page's corner without one, or when that
/// is a static `<body>`).
fn offsets(ctx: &mut Context, id: NodeId) -> JsResult<(f32, f32)> {
    let Some(rect) = with_layout(ctx, |root| border_rect_of(root, id))? else {
        return Ok((0.0, 0.0));
    };
    let parent = offset_parent(ctx, id)?;
    let body = body_id(&super::doc_state_shared(ctx)?.borrow());
    let from = with_tree(ctx, |root, styled| {
        let b = box_for(root, parent?)?;
        let page = parent == body && b.style(styled)?.position == Position::Static;
        (!page).then(|| b.dimensions().padding_box())
    })?;
    let from = from.unwrap_or_default();
    Ok((rect.x - from.x, rect.y - from.y))
}

/// CSSOM View: the nearest ancestor that is positioned, the `<body>` or — for a
/// static element — a table or table cell; none for `<body>`, the root, a
/// `position: fixed` element or one without a box.
fn offset_parent(ctx: &mut Context, id: NodeId) -> JsResult<Option<NodeId>> {
    let shared = super::doc_state_shared(ctx)?;
    if is_root(ctx, id) || body_id(&shared.borrow()) == Some(id) {
        return Ok(None);
    }
    with_tree(ctx, |root, styled| {
        let position = |n| styled.get(n).map_or(Position::Static, |s| s.position);
        box_for(root, id).filter(|_| position(id) != Position::Fixed)?;
        let doc = shared.borrow();
        let mut up = doc.parent(id);
        while let Some(n) = up {
            let table = matches!(doc.tag_name(n), Some("td" | "th" | "table"));
            if position(n) != Position::Static
                || doc.tag_name(n) == Some("body")
                || table && position(id) == Position::Static
            {
                return Some(n);
            }
            up = doc.parent(n);
        }
        None
    })
}

/// `element.offsetParent`.
pub(crate) fn get_offset_parent(
    this: &JsValue,
    _args: &[JsValue],
    ctx: &mut Context,
) -> JsResult<JsValue> {
    let id = this_node(this)?.id;
    let parent = offset_parent(ctx, id)?;
    wrap_opt(parent, ctx)
}

/// The first `<body>` element in document order, if any.
fn body_id(doc: &starfish_dom::Document) -> Option<starfish_dom::NodeId> {
    let mut stack = vec![doc.root()];
    while let Some(n) = stack.pop() {
        if doc.tag_name(n) == Some("body") {
            return Some(n);
        }
        for c in doc.children(n).into_iter().rev() {
            stack.push(c);
        }
    }
    None
}
