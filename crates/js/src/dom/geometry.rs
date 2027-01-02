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
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use boa_engine::{Context, JsNativeError, JsResult, JsValue};
use starfish_dom::{Document, DocumentMode, NodeId, NodeKind};
use starfish_layout::snap::Snapper;
use starfish_layout::{
    has_plane, preserves_3d, transform_of, BoxKind, BoxStyleRef, Contents, DefaultMeasurer,
    Dimensions, LayoutBox, Line, Place, Rect, Rects,
    TextMeasurer,
};
use starfish_style::{ComputedStyle, PointerEvents, Position, PseudoElement, StyledTree, Visibility};

use super::{wrap_opt, DomState, NodeHandle};

thread_local! {
    static MEASURER: RefCell<Option<Rc<dyn TextMeasurer>>> = const { RefCell::new(None) };
}

/// E105-M3c: what documents whose scripts start from now on measure text with
/// (per thread; a later call replaces it).
pub fn set_text_measurer(m: Rc<dyn TextMeasurer>) {
    MEASURER.with(|c| c.replace(Some(m)));
}

/// E156-M2: what paint knows of a page that is laid out.
#[derive(Clone, Copy)]
pub struct Painting {
    /// The boxes in the order they are painted in; without those that show their back.
    pub order: fn(&LayoutBox, &StyledTree, &Document) -> Vec<*const LayoutBox>,
    /// The shapes at a point of an `<svg>` with this content box, the topmost last.
    #[allow(clippy::type_complexity)]
    pub shapes_at:
        fn(&Document, &StyledTree, &dyn TextMeasurer, NodeId, Rect, (f32, f32)) -> Vec<NodeId>,
    /// E207-M4: whether a point is in a border box with the corners of this style; with
    /// these borders, in the padding box.
    pub within: fn(&ComputedStyle, Rect, Option<starfish_layout::EdgeSizes>, (f32, f32)) -> bool,
    /// E234-M5: pictures of a page with its boxes and styles (for a view transition): of the
    /// whole page, or of an element of it.
    #[allow(clippy::type_complexity)]
    pub capture: fn(
        (&LayoutBox, &StyledTree, &Document),
        &dyn TextMeasurer,
        (&starfish_net::Url, &dyn starfish_net::ResourceLoader),
        starfish_style::Viewport,
        &[Option<NodeId>],
    ) -> Vec<Option<Rc<dyn std::any::Any>>>,
    /// The box around the text of a `<text>`, or an element in one, in its user space.
    pub text_box: fn(&Document, &StyledTree, &dyn TextMeasurer, NodeId) -> Option<Rect>,
}

thread_local! {
    static PAINTING: std::cell::Cell<Option<Painting>> = const { std::cell::Cell::new(None) };
}

/// E156-M2: as [`set_text_measurer`]. Without it what is later in the document is on top.
pub fn set_painting(p: Painting) {
    PAINTING.set(Some(p));
}

pub(super) fn painting() -> Option<Painting> {
    PAINTING.get()
}

/// E156-M3: the box around the text of an SVG element.
pub(super) fn svg_text_box(ctx: &mut Context, id: NodeId) -> JsResult<Option<Rect>> {
    let Some(p) = PAINTING.get() else { return Ok(None) };
    let measurer = ctx.realm().host_defined().get::<DomState>().map(|s| s.measurer.borrow().clone());
    let Some(measurer) = measurer else { return Ok(None) };
    with_tree(ctx, |root, styled| (p.text_box)(root.doc, styled, &*measurer, id))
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
fn with_layout<R>(ctx: &mut Context, f: impl FnOnce(&Boxes) -> R) -> JsResult<R> {
    with_tree(ctx, |root, _| f(root))
}

/// The root box of a document. E146-M4: with that, [`box_for`] knows the way.
pub(super) struct Boxes<'a> {
    pub root: &'a LayoutBox,
    pub doc: &'a Document,
}

impl std::ops::Deref for Boxes<'_> {
    type Target = LayoutBox;
    fn deref(&self) -> &LayoutBox {
        self.root
    }
}

/// `with_layout`, with the styles of the boxes.
fn with_tree<R>(ctx: &mut Context, f: impl FnOnce(&Boxes, &StyledTree) -> R) -> JsResult<R> {
    crate::frames::fit(ctx);
    super::animation::flush(ctx); // E139-M1
    let host = ctx.realm().host_defined();
    let state = host
        .get::<DomState>()
        .ok_or_else(|| JsNativeError::typ().with_message("DOM not initialized"))?;
    let shown = state.laid_out();
    let root = shown.root.as_ref().expect("laid out");
    Ok(f(&Boxes { root, doc: &shown.doc }, &shown.styled))
}

/// The boxes are up to date, and what snaps is where it does.
pub(crate) fn laid_out(ctx: &mut Context) -> JsResult<()> {
    with_tree(ctx, |_, _| ())
}

/// E108-M7: the rectangles of `id` (one per line for an inline element) on the
/// page; `seen`: as scrolled and transformed there.
fn rects_of(ctx: &mut Context, id: NodeId, area: fn(&Dimensions) -> Rect, seen: bool) -> JsResult<Vec<Rect>> {
    crate::frames::fit(ctx);
    super::animation::flush(ctx); // E139-M1
    let host = ctx.realm().host_defined();
    let state = host
        .get::<DomState>()
        .ok_or_else(|| JsNativeError::typ().with_message("DOM not initialized"))?;
    let shown = state.laid_out();
    let root = shown.root.as_ref().expect("laid out");
    let (doc, measurer) = (state.doc.borrow(), state.measurer.borrow());
    Ok(Rects { doc: &doc, styled: &shown.styled, measurer: &**measurer, area, seen }.of(root, id))
}

/// The border box of `id`, around all its lines.
fn border_rect_of(ctx: &mut Context, id: NodeId) -> JsResult<Option<Rect>> {
    Ok(rects_of(ctx, id, Dimensions::border_box, false)?.into_iter().reduce(around))
}

fn around(a: Rect, b: Rect) -> Rect {
    let (x, y) = (a.x.min(b.x), a.y.min(b.y));
    let (right, bottom) = ((a.x + a.width).max(b.x + b.width), (a.y + a.height).max(b.y + b.height));
    Rect { x, y, width: right - x, height: bottom - y }
}

/// As [`border_rect_of`] but returns the padding box (content + padding); none
/// for an inline element.
fn padding_rect_of(root: &Boxes, styled: &StyledTree, id: starfish_dom::NodeId) -> Option<Rect> {
    let b = box_for(root, id).filter(|b| !matches!(b.kind(), BoxKind::InlineBox | BoxKind::TextRun | BoxKind::Marker))?;
    // E108-M7: collapsed borders are in the table. E207-M4: a table is in a box without borders
    // of its own (CSS Tables 3 §3.1), with its captions.
    let collapsed = b.border_lines.is_some() || b.is_table(styled);
    Some(if collapsed { b.dimensions().border_box() } else { b.dimensions().padding_box() })
}

/// First layout box whose style ref is `id` (pre-order, excluding `LineBox`).
pub(super) fn box_for<'a>(root: &Boxes<'a>, id: starfish_dom::NodeId) -> Option<&'a LayoutBox> {
    fn find<'a>(b: &'a LayoutBox, id: NodeId, line: &Line) -> Option<&'a LayoutBox> {
        if b.style.node() == id && b.kind() != BoxKind::LineBox {
            return Some(b);
        }
        b.children().iter().filter(|c| line.may_hold(c)).find_map(|c| find(c, id, line))
    }
    let found = find(root.root, id, &Line::of(root.doc, id));
    if starfish_layout::check_incremental() {
        let any = find(root.root, id, &Line::any()).map(std::ptr::from_ref);
        let same = found.map(std::ptr::from_ref) == any;
        assert!(same, "STARFISH_CHECK_INCREMENTAL: a box off the line");
    }
    found
}

/// The `NodeHandle` of `this`, or a `TypeError`.
fn this_node(this: &JsValue) -> JsResult<NodeHandle> {
    NodeHandle::from_this(this)
}

/// E108-M3: what layout made of `id` (E231-M5: or its `pseudo`), for `getComputedStyle`:
/// `None` without a box.
pub(crate) fn used_box(ctx: &mut Context, id: NodeId, pseudo: Option<PseudoElement>) -> JsResult<Option<starfish_style::serialize::Used>> {
    fn find<'a>(b: &'a LayoutBox, of: &BoxStyleRef) -> Option<&'a LayoutBox> {
        (b.style == *of && !matches!(b.kind(), BoxKind::LineBox)).then_some(b).or_else(|| b.children().iter().find_map(|c| find(c, of)))
    }
    fn marker(b: &LayoutBox, id: NodeId) -> Option<&LayoutBox> {
        let own = matches!(&b.style, BoxStyleRef::Node(n) | BoxStyleRef::Generated { origin: n, side: PseudoElement::Marker } if *n == id);
        (own && b.kind() == BoxKind::Marker).then_some(b).or_else(|| b.children().iter().find_map(|c| marker(c, id)))
    }
    with_layout(ctx, |root| {
        let b = match pseudo {
            // (E236-M4: a marker no rule is for has the style of its item.)
            Some(PseudoElement::Marker) => marker(root.root, id)?,
            Some(side) => find(root.root, &BoxStyleRef::Generated { origin: id, side })?,
            None => box_for(root, id)?,
        };
        let d = b.dimensions();
        let edges = |e: &starfish_layout::EdgeSizes| [e.top, e.right, e.bottom, e.left];
        Some(starfish_style::serialize::Used {
            width: d.content.width,
            height: d.content.height,
            margin: edges(&d.margin),
            trimmed: b.margins_off(),
            padding: edges(&d.padding),
            border: edges(&d.border),
            auto_min: false,
            inline: matches!(b.kind(), BoxKind::InlineBox | BoxKind::TextRun | BoxKind::LineBox),
            inset: b.insets(),
        })
    })
}

/// E227-M2: the insets of `id`, or a pseudo-element of it, where it is absolutely positioned, and
/// its style where an anchor places it.
pub(crate) fn placed_style(ctx: &mut Context, id: NodeId, pseudo: Option<PseudoElement>) -> JsResult<Option<(Option<ComputedStyle>, [f32; 4])>> {
    let of = match pseudo {
        Some(side) => BoxStyleRef::Generated { origin: id, side },
        None => BoxStyleRef::Node(id),
    };
    fn find<'a>(b: &'a LayoutBox, of: &BoxStyleRef) -> Option<&'a LayoutBox> {
        (b.style == *of && b.insets().is_some()).then_some(b).or_else(|| b.children().iter().find_map(|c| find(c, of)))
    }
    with_layout(ctx, |root| {
        let b = find(root.root, &of)?;
        Some((b.anchored().map(|a| (*a.computed).clone()), b.insets()?))
    })
}

/// E201-M1: the value of `grid-template-columns` (`axis` 0) or `-rows` of the grid `id`
/// as laid out; `None` without a box.
pub(crate) fn grid_tracks(ctx: &mut Context, id: NodeId, axis: usize) -> JsResult<Option<String>> {
    with_layout(ctx, |root| {
        let t = &box_for(root, id)?.grid_tracks.as_ref()?[axis];
        Some(starfish_style::serialize::used_tracks(&t.sizes, &t.names, t.subgrid))
    })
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
    let v = border_rect_of(ctx, id)?.map_or(0, |r| round_px(r.width));
    Ok(JsValue::from(v))
}

pub(crate) fn get_offset_height(
    this: &JsValue,
    _args: &[JsValue],
    ctx: &mut Context,
) -> JsResult<JsValue> {
    let id = this_node(this)?.id;
    let v = border_rect_of(ctx, id)?.map_or(0, |r| round_px(r.height));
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
    let v = with_tree(ctx, |root, styled| {
        padding_rect_of(root, styled, id).map_or(0, |r| round_px(r.width))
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
    let v = with_tree(ctx, |root, styled| {
        padding_rect_of(root, styled, id).map_or(0, |r| round_px(r.height))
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

/// `scrollWidth` / `scrollHeight`; those of what stands for the window are the page's.
fn scroll_size(ctx: &mut Context, id: NodeId) -> JsResult<(f32, f32)> {
    let quirks = in_quirks(ctx);
    if !quirks && is_root(ctx, id) || quirks && scrolling_body(ctx)? == Some(id) {
        return page_extent(ctx);
    }
    with_tree(ctx, |root, styled| {
        let Some(b) = box_for(root, id) else { return (0.0, 0.0) };
        let (w, h) = b.scroll_extent(styled);
        let border = b.dimensions().border_box();
        if b.is_table(styled) { (w.max(border.width), h.max(border.height)) } else { (w, h) }
    })
}

/// The size of the window, `id` being the root element or, in quirks mode, the `<body>`
/// (whose `client*` are the window's).
fn window_of(ctx: &Context, id: NodeId) -> Option<(f32, f32)> {
    let host = ctx.realm().host_defined();
    let state = host.get::<DomState>()?;
    let (vp, quirks) = (state.viewport.get(), in_quirks(ctx));
    let body = || body_of(&state.doc.borrow()) == Some(id);
    (if quirks { body() } else { is_root(ctx, id) }).then_some((vp.width, vp.height))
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
    let vp = ctx.realm().host_defined().get::<DomState>().map(|s| s.viewport.get());
    let vp = vp.unwrap_or(800.0.into());
    with_tree(ctx, |root, styled| root.page_extent(styled, (vp.width, vp.height)))
}

/// E197-M1: how wide the page is that the window scrolls over.
pub(crate) fn page_width(ctx: &mut Context) -> JsResult<f32> {
    let vp = ctx.realm().host_defined().get::<DomState>().map(|s| s.viewport.get());
    let vp = vp.unwrap_or(800.0.into());
    with_tree(ctx, |b, styled| starfish_layout::page_extent(b.root, styled, b.doc, (vp.width, vp.height)).0)
}

/// Can scripts scroll `id`? With `clips`: does it cut off what is outside?
pub(crate) fn is_scroller(ctx: &mut Context, id: NodeId, clips: bool) -> JsResult<bool> {
    with_tree(ctx, |root, styled| {
        let Some(b) = box_for(root, id) else {
            return false;
        };
        let overflow = b.overflow(styled);
        if clips {
            return !overflow.visible();
        }
        let pad = b.dimensions().padding_box();
        let (w, h) = b.scroll_extent(styled);
        overflow.scrolls() && (w > pad.width || h > pad.height)
    })
}

/// Scroll the element `id` to `to`, as far as it goes. Returns where that is, if it is
/// somewhere else. `only_ask`: do not move it.
pub(crate) fn scroll_to(ctx: &mut Context, id: NodeId, to: (f32, f32), only_ask: bool) -> JsResult<Option<(f32, f32)>> {
    let range = with_tree(ctx, |root, styled| {
        let b = box_for(root, id)?;
        b.overflow(styled).scrolls().then(|| b.scroll_range(styled))
    })?;
    let Some([x, y]) = range else {
        return Ok(None);
    };
    let to = (to.0.clamp(x.0, x.1), to.1.clamp(y.0, y.1));
    let host = ctx.realm().host_defined();
    let Some(state) = host.get::<DomState>() else {
        return Ok(None);
    };
    let mut doc = state.doc.borrow_mut();
    if doc.scroll_offset(id) == to {
        return Ok(None);
    }
    if only_ask {
        return Ok(Some(to));
    }
    let old = doc.mutation_version();
    doc.set_scroll_offset(id, to.0, to.1);
    // Styles and boxes do not depend on it.
    let now = doc.mutation_version();
    if let Some(s) = state.shown.borrow_mut().as_mut() {
        s.scrolled(old, now);
    }
    Ok(Some(to))
}

/// E226-M1: what `f` says of the scroll container `id` that snaps, in the document, scrolled
/// by this much. `None`: it does not snap.
pub(crate) fn with_snapper<R>(
    ctx: &mut Context,
    id: NodeId,
    f: impl FnOnce(&Snapper, &Document, (f32, f32)) -> R,
) -> JsResult<Option<R>> {
    if !starfish_css::snap_seen() {
        return Ok(None);
    }
    super::animation::flush(ctx);
    let host = ctx.realm().host_defined();
    let Some(state) = host.get::<DomState>() else { return Ok(None) };
    let shown = state.laid_out();
    let (root, doc) = (shown.root.as_ref().expect("laid out"), state.doc.borrow());
    let Some(snapper) = state.snapper(root, &shown.styled, &shown.doc, id) else { return Ok(None) };
    let at = if id == root.style.node() { state.view.scroll.get() } else { doc.scroll_offset(id) };
    Ok(Some(f(&snapper, &doc, at)))
}

/// E207-M4: the scroll offset `at` of `id` within what there is to scroll now.
pub(crate) fn in_range(ctx: &mut Context, id: NodeId, at: (f32, f32)) -> JsResult<(f32, f32)> {
    if at == (0.0, 0.0) {
        return Ok(at); // the common case needs no layout
    }
    let range = with_tree(ctx, |root, styled| box_for(root, id).map(|b| b.scroll_range(styled)))?;
    Ok(range.map_or(at, |[x, y]| (at.0.clamp(x.0, x.1), at.1.clamp(y.0, y.1))))
}

/// E207-M2: whether the element (`None`: the window) has `scroll-behavior: smooth`.
pub(crate) fn scrolls_smoothly(ctx: &mut Context, id: Option<NodeId>) -> JsResult<bool> {
    with_tree(ctx, |root, styled| {
        let style = styled.get(id.unwrap_or(root.style.node()));
        let behavior = style.and_then(|s| s.scroll_snap.as_ref()?.behavior.as_deref());
        behavior.is_some_and(|b| b.eq_ignore_ascii_case("smooth"))
    })
}

/// E207-M3: the scroll containers that move `id`, from the inside: those its containing
/// blocks are in; last what stands for the window, unless `id` is fixed to that.
pub(crate) fn scrollers(ctx: &mut Context, id: NodeId) -> JsResult<Vec<NodeId>> {
    fn way<'a>(b: &'a LayoutBox, id: NodeId, line: &Line, path: &mut Vec<&'a LayoutBox>) -> bool {
        path.push(b);
        let found = b.style.node() == id && b.kind() != BoxKind::LineBox
            || b.children().iter().any(|c| line.may_hold(c) && way(c, id, line, path));
        if !found {
            path.pop();
        }
        found
    }
    let window = match in_quirks(ctx) {
        true => scrolling_body(ctx)?,
        false => with_tree(ctx, |root, _| Some(root.style.node()))?,
    };
    with_tree(ctx, |root, styled| {
        let (mut path, mut out) = (Vec::new(), Vec::new());
        // (What has no box of its own, a shape or an empty inline element, is in one.)
        for n in std::iter::successors(Some(id), |&n| root.doc.composed_parent(n)) {
            if way(root.root, n, &Line::of(root.doc, n), &mut path) {
                break;
            }
        }
        let position = |b: &LayoutBox| b.own_style(styled).map_or(Position::Static, |s| s.position);
        let Some(mut fixed_to) = path.pop() else { return out };
        let mut held = position(fixed_to);
        // (What the root has holds nothing in the window.)
        for b in path.iter().skip(1).rev() {
            let (absolute, fixed) = b.holds(styled);
            if held == Position::Absolute && !absolute || held == Position::Fixed && !fixed {
                continue;
            }
            if matches!(b.kind(), BoxKind::LineBox | BoxKind::AnonymousBlock) {
                continue;
            }
            if b.overflow(styled).scrolls() {
                out.push(b.style.node());
            }
            held = position(b);
            fixed_to = b;
        }
        // (E227-M5: one whose anchor is scrolled goes with that.)
        if held != Position::Fixed || fixed_to.anchored().is_some_and(|a| a.follows) {
            out.extend(window);
        }
        out
    })
}

/// E207-M3: on which axes the content of `id` starts at the right and at the bottom,
/// whether its lines are vertical, its `scroll-margin` and its `scroll-padding`.
#[allow(clippy::type_complexity)]
pub(crate) fn scroll_area(ctx: &mut Context, id: NodeId) -> JsResult<([bool; 2], bool, [f32; 4], [f32; 4], bool)> {
    let vp = ctx.realm().host_defined().get::<DomState>().map(|s| s.viewport.get());
    let window = vp.filter(|_| is_root(ctx, id)).map(|vp| (vp.width, vp.height));
    with_tree(ctx, |root, styled| {
        let Some(s) = styled.get(id) else { return Default::default() };
        let port = || box_for(root, id).map(|b| b.dimensions().padding_box());
        let port = window.or_else(|| port().map(|p| (p.width, p.height))).unwrap_or_default();
        let p = s.scroll_padding();
        let padding = [p[0].resolve(port.1), p[1].resolve(port.0), p[2].resolve(port.1), p[3].resolve(port.0)];
        let (far, vertical) = (s.starts_far(), s.writing_mode.is_vertical());
        let far = if vertical { [s.writing_mode.from_right(), far] } else { [far, false] };
        let sticky = |&n: &NodeId| styled.get(n).is_some_and(|s| s.position == Position::Sticky);
        let around = std::iter::successors(Some(id), |&n| root.doc.composed_parent(n)).find(sticky);
        let stuck = around.and_then(|n| box_for(root, n)).is_some_and(LayoutBox::is_stuck);
        (far, vertical, s.scroll_margin(), padding, stuck)
    })
}

fn in_quirks(ctx: &Context) -> bool {
    let host = ctx.realm().host_defined();
    host.get::<DomState>().is_some_and(|s| s.doc.borrow().mode() == DocumentMode::Quirks)
}

fn root_of(doc: &Document) -> Option<NodeId> {
    doc.children(doc.root()).into_iter().find(|&n| doc.tag_name(n).is_some())
}

/// E207-M4: "the body element".
fn body_of(doc: &Document) -> Option<NodeId> {
    let html = |n: NodeId, tag| !doc.has_own_namespace(n) && doc.tag_name(n) == Some(tag);
    let root = root_of(doc).filter(|&n| html(n, "html"))?;
    doc.children(root).into_iter().find(|&n| html(n, "body"))
}

/// E207-M4: the `<body>` when it stands for the window, in a document in quirks mode: it
/// does unless it is a scroll container of its own ("potentially scrollable").
pub(crate) fn scrolling_body(ctx: &mut Context) -> JsResult<Option<NodeId>> {
    with_tree(ctx, |root, styled| {
        let body = body_of(root.doc)?;
        let own = |n| styled.get(n).map(|s| s.overflow);
        let around = own(root.doc.parent(body)?).is_some_and(|o| !o.visible());
        let own = own(body).is_some_and(|o| o.scrolls()) && box_for(root, body).is_some();
        (!(around && own)).then_some(body)
    })
}

/// The "border" / "padding" / "content" boxes of `id` in the window: where the
/// window and the scrollers around it have moved them.
pub(crate) fn client_boxes(ctx: &mut Context, id: NodeId, which: &str) -> JsResult<Vec<Rect>> {
    let area = match which {
        "content" => Dimensions::content_box,
        "padding" => Dimensions::padding_box,
        _ => Dimensions::border_box,
    };
    let rects = rects_of(ctx, id, area, true)?;
    let scroll = ctx.realm().host_defined().get::<DomState>().map(|s| s.view.scroll.get());
    let (x, y) = scroll.unwrap_or_default();
    Ok(rects.into_iter().map(|r| Rect { x: r.x - x, y: r.y - y, ..r }).collect())
}

/// E151-M3: the rectangles of what is between two boundary points in the window
/// (CSSOM View §Range): of the elements in it whose parent is not, and of the text.
pub(crate) fn range_boxes(
    ctx: &mut Context,
    (start, end): ((NodeId, u32), (NodeId, u32)),
) -> JsResult<Vec<Rect>> {
    let host = ctx.realm().host_defined();
    let state = host
        .get::<DomState>()
        .ok_or_else(|| JsNativeError::typ().with_message("DOM not initialized"))?;
    let shown = state.laid_out();
    let root = shown.root.as_ref().expect("laid out");
    let (doc, measurer) = (state.doc.borrow(), state.measurer.borrow());
    // (Not past a shadow root, E230-M3.)
    let up = |n| std::iter::successors(Some(n), |&n| doc.parent(n).filter(|_| doc.shadow_mode(n).is_none()));
    let after = |n| up(n).find_map(|n| doc.next_sibling(n));
    // The nodes from the first in it to the first past it, in tree order.
    let at = |(n, i): (NodeId, u32)| {
        let mut kids = std::iter::successors(doc.first_child(n), |&n| doc.next_sibling(n));
        kids.nth(i as usize).or_else(|| after(n))
    };
    let is_text = |n| matches!(doc.kind(n), NodeKind::Text(_));
    let first = if is_text(start.0) { Some(start.0) } else { at(start) };
    let past = if is_text(end.0) { after(end.0) } else { at(end) };
    let mut around: HashSet<_> = up(start.0).chain(up(end.0)).collect();
    let next = |&n: &NodeId| doc.first_child(n).or_else(|| after(n));
    let (mut boxless, mut order, mut elements, mut texts) = (HashSet::new(), Vec::new(), HashSet::new(), HashMap::new());
    for n in std::iter::successors(first, next).take_while(|n| Some(*n) != past) {
        if is_text(n) {
            let from = if n == start.0 { start.1 } else { 0 };
            texts.insert(n, (from, if n == end.0 { end.1 } else { u32::MAX }));
        } else if doc.tag_name(n).is_none() || around.contains(&n) {
            continue;
        } else if shown.styled.get(n).is_some_and(|s| s.display == starfish_style::Display::Contents) {
            boxless.insert(n); // E207-M4: what is in it stands for it
            continue;
        } else if doc.parent(n).is_none_or(|p| around.contains(&p) || boxless.contains(&p)) {
            elements.insert(n);
        }
        order.push(n);
    }
    let measurer = &**measurer;
    // E230-M3: and the elements of shadow trees that they are shown in.
    if doc.has_shadow_trees() {
        for &n in order.iter().chain([&start.0]) {
            around.extend(std::iter::successors(doc.flat_parent(n), |&n| doc.flat_parent(n)));
        }
    }
    let contents =
        Contents { doc: &doc, styled: &shown.styled, measurer, elements, around, texts };
    let mut found = contents.rects(root);
    let (x, y) = state.view.scroll.get();
    let rects = order.into_iter().filter_map(|n| found.remove(&n)).flatten();
    Ok(rects.map(|r| Rect { x: r.x - x, y: r.y - y, ..r }).collect())
}

/// The box around them.
pub(crate) fn client_box(ctx: &mut Context, id: NodeId, which: &str) -> JsResult<Option<Rect>> {
    Ok(client_boxes(ctx, id, which)?.into_iter().reduce(around))
}

/// The elements with a box at the point `at` of the window, the last painted
/// first; the root element is everywhere.
pub(crate) fn elements_at(ctx: &mut Context, at: (f32, f32)) -> JsResult<Vec<NodeId>> {
    let vp = ctx.realm().host_defined().get::<DomState>().map(|s| s.viewport.get());
    if vp.is_none_or(|vp| at.0 < 0.0 || at.1 < 0.0 || at.0 >= vp.width || at.1 >= vp.height) {
        return Ok(Vec::new());
    }
    Ok(hits(ctx, at, None)?.0)
}

/// E156-M1: the point `at` of the window from the padding edge of `id`, in the space
/// of that; for an inline element, from the block it is in (as Chrome).
pub(crate) fn offset_in(ctx: &mut Context, id: NodeId, at: (f32, f32)) -> JsResult<Option<(f32, f32)>> {
    let shared = super::doc_state_shared(ctx)?;
    let block = with_tree(ctx, |_, styled| {
        let doc = shared.borrow();
        let inline = |n: &NodeId| styled.get(*n).is_some_and(|s| s.display == starfish_style::Display::Inline);
        let replaced = |n: &NodeId| matches!(doc.tag_name(*n), Some("img" | "svg" | "canvas" | "video" | "iframe" | "input" | "select" | "textarea" | "button"));
        std::iter::successors(Some(id), |&n| doc.parent(n)).find(|n| !inline(n) || replaced(n))
    })?;
    Ok(hits(ctx, at, block.map(|b| (b, b == id)))?.1)
}

/// The elements at a point of the window, and where that is in the box of `target` (from
/// its padding edge?).
#[allow(clippy::type_complexity)]
fn hits(
    ctx: &mut Context,
    at: (f32, f32),
    target: Option<(NodeId, bool)>,
) -> JsResult<(Vec<NodeId>, Option<(f32, f32)>)> {
    let shared = super::doc_state_shared(ctx)?;
    let window = |s: &DomState| (s.view.scroll.get(), s.measurer.borrow().clone());
    let Some((scroll, measurer)) = ctx.realm().host_defined().get::<DomState>().map(window) else {
        return Ok(Default::default());
    };
    /// The point in the boxes there, how near it is, and where they are (E148-M3).
    #[derive(Clone, Copy)]
    struct Hit {
        at: (f32, f32),
        near: f64,
        place: Place,
        /// The boxes there are in one space with their parent.
        shared: bool,
        /// Their parent shows its back, which it hides.
        hidden: bool,
    }
    struct Page<'a> {
        at: (f32, f32),
        rects: Rects<'a>,
        root: NodeId,
        target: Option<(NodeId, bool)>,
        in_target: Option<(f32, f32)>,
    }
    fn walk(
        b: &LayoutBox,
        at: [Hit; 3], // for boxes in the flow, absolute and fixed ones (E108-M8)
        page: &mut Page,
        out: &mut Vec<(NodeId, f64, *const LayoutBox)>,
    ) {
        if page.in_target.is_some() {
            return;
        }
        let (doc, styled) = (page.rects.doc, page.rects.styled);
        let own = match b.own_style(styled).map(|s| s.position) {
            Some(Position::Absolute) => at[1],
            Some(Position::Fixed) => at[2],
            _ => at[0],
        };
        // (A line or an anonymous box has the style of the element it is in.)
        use BoxKind::{AnonymousBlock, LineBox, TextRun};
        let part = matches!(b.kind(), LineBox | AnonymousBlock | TextRun);
        let node = !part && !matches!(b.style, BoxStyleRef::Anonymous(_));
        if own.hidden && node && !(own.shared && has_plane(b, styled)) {
            return; // on the side of its parent that is not seen
        }
        let mut outer = at;
        let (from, shares) = (out.len(), preserves_3d(b, styled));
        let mut hit = own;
        if transform_of(b, styled).is_some() || own.place.space.is_some() {
            hit.place = own.place.of(b, styled, Some(doc));
            let there = hit.place.back(page.at);
            let there = there.filter(|_| !own.at.0.is_nan() && !hit.place.hides(b, styled));
            // Nothing in it is there, but what turns in one space with it; if it is
            // cut away, that neither.
            if there.is_none() && (!shares || own.at.0.is_nan()) {
                return;
            }
            let (at, near) = there.unwrap_or(((f32::INFINITY, f32::INFINITY), 0.0));
            hit.at = at;
            if own.shared || shares {
                hit.near = near;
            }
        }
        let at = hit.at;
        let inside = |r: Rect| at.0 >= r.x && at.0 < r.x + r.width && at.1 >= r.y && at.1 < r.y + r.height;
        let id = b.style.node();
        let element = matches!(b.style, BoxStyleRef::Node(_)) && doc.tag_name(id).is_some();
        // E234-M6: what is painted in a pseudo-element is not where it is.
        if element && page.target.is_none() && doc.transition().is_some_and(|t| t.takes(id)) && id != page.root {
            return;
        }
        if let Some((_, padding)) = page.target.filter(|t| t.0 == id && element && node && page.in_target.is_none()) {
            let from = if padding { b.dimensions().padding_box() } else { b.dimensions().border_box() };
            page.in_target = Some((at.0 - from.x, at.1 - from.y));
        }
        let taken = |n: NodeId| {
            let takes = |s: &ComputedStyle| {
                s.visibility == Visibility::Visible && s.pointer_events != PointerEvents::None
            };
            styled.get(n).is_some_and(takes) && !b.ellipsis_hidden && !doc.is_inert(n)
        };
        // E207-M4: nor are the rows of a table hit, but its cells (as in browsers).
        let row = |s: &ComputedStyle| s.display.is_row_group() || s.display == starfish_style::Display::TableRow;
        let row = node && b.own_style(styled).is_some_and(row);
        let cornered = |inner| {
            let border = b.dimensions().border_box();
            let style = b.own_style(styled).filter(|s| s.border_radius != [0.0; 4] || s.border_radius_pct != [0.0; 4]);
            style.zip(PAINTING.get()).is_none_or(|(s, p)| (p.within)(s, border, inner, at))
        };
        if element && !row && taken(id) && (node || !own.hidden) && inside(b.dimensions().border_box()) && cornered(None) {
            // E178-M2: the area of an image map is there in place of the image.
            let content = b.dimensions().content;
            let area = doc.area_at(id, (at.0 - content.x, at.1 - content.y));
            // E230-M3: text that is shown by a slot is of the host.
            let slotted = !node && doc.tag_name(id) == Some("slot") && !doc.slot_assigned_nodes(id).is_empty();
            let host = doc.enclosing_shadow_root(id).filter(|_| slotted).and_then(|r| doc.parent(r));
            out.push((area.or(host).unwrap_or(id), hit.near, b));
        }
        // E156-M3: the shapes in it, also out of it.
        if let Some(p) = PAINTING.get().filter(|_| b.kind() == BoxKind::Svg && at.0.is_finite() && !doc.is_inert(id)) {
            let content = b.dimensions().content;
            if inside(content) || b.overflow(styled).visible() {
                let shapes = (p.shapes_at)(doc, styled, page.rects.measurer, id, content, at);
                out.extend(shapes.into_iter().map(|n| (n, hit.near, b as *const _)));
            }
        }
        // E156-M2: the space between the parts of an inline element.
        let line = b.dimensions().border_box();
        if b.kind() == BoxKind::LineBox && (at.1 - line.y).abs() < 2.0 * line.height && !own.hidden {
            let there = page.rects.inlines(b).into_iter().filter(|(n, r)| inside(*r) && taken(*n));
            out.extend(there.map(|(n, _)| (n, hit.near, b as *const _)));
        }
        let mut by = (0.0, 0.0);
        if !b.overflow(styled).visible() && b.kind() != BoxKind::LineBox {
            by = doc.scroll_offset(id);
            let (x, y) = by;
            // Nothing in it is out there, but what is not held by it.
            let border = b.dimensions().border;
            let cut = page.target.is_none() && !(inside(b.clip_edge(styled)) && cornered(Some(border))); // E142-M1
            hit.at = if cut { (f32::NAN, f32::NAN) } else { (at.0 + x, at.1 + y) };
        }
        let places = hit.place.within(outer.map(|h| h.place), b, styled, by);
        hit.shared = shares || own.shared && !node;
        hit.hidden = own.hidden && !node || shares && hit.place.hides(b, styled);
        let (absolute, fixed) = b.holds(styled);
        outer[0] = hit;
        for (h, holds) in outer[1..].iter_mut().zip([absolute, fixed]) {
            *h = if holds { hit } else { Hit { shared: h.shared && !node, ..*h } };
        }
        outer.iter_mut().zip(places).for_each(|(h, p)| h.place = p);
        b.children().iter().for_each(|c| walk(c, outer, page, out));
        // E148-M3: the nearest is the last one in what is one space.
        if shares && !own.shared {
            out[from..].sort_by_key(|h| (h.1 * 100.0).round() as i64);
            out[from..].iter_mut().for_each(|h| h.1 = own.near);
        }
    }
    let at = (at.0 + scroll.0, at.1 + scroll.1);
    let (mut out, in_target) = with_tree(ctx, |root, styled| {
        let mut out = vec![(root.style.node(), 0.0, std::ptr::from_ref(root.root))];
        let hit = Hit { at, near: 0.0, place: Place::default(), shared: false, hidden: false };
        let doc = shared.borrow();
        let area = Dimensions::border_box;
        let rects = Rects { doc: &doc, styled, measurer: &*measurer, area, seen: false };
        let mut page = Page { at, rects, root: root.style.node(), target, in_target: None };
        walk(root, [hit; 3], &mut page, &mut out);
        // What is in another thing is painted after it, but with a negative `z-index`: only
        // for the rest is the order asked for, which goes over the whole page.
        let within = |of: NodeId, n: NodeId| std::iter::successors(Some(n), |&n| doc.parent(n)).any(|n| n == of);
        let below = |n: NodeId| styled.get(n).is_some_and(|s| s.z_index.is_some_and(|z| z < 0));
        let nested = out.windows(2).all(|h| within(h[0].0, h[1].0) && !below(h[1].0));
        if let Some(p) = PAINTING.get().filter(|_| target.is_none() && !nested) {
            let order: HashMap<_, _> = (p.order)(root, styled, &doc).into_iter().zip(0..).collect();
            out.sort_by_key(|h| order.get(&h.2).copied().unwrap_or(0));
        }
        (out.into_iter().map(|p| p.0).collect::<Vec<_>>(), page.in_target)
    })?;
    out.reverse();
    // E234-M6: a pseudo-element of a view transition is hit as the root element is, which all
    // hits are while the page shows what was there before.
    {
        let doc = shared.borrow();
        let held = doc.transition().is_some_and(|t| t.held.is_some());
        out.iter_mut().for_each(|n| *n = doc.originating(*n));
        out.retain(|n| !held || Some(*n) == doc.document_element());
    }
    let mut seen = std::collections::HashSet::new();
    // (Without a root element, that is the document.)
    out.retain(|n| shared.borrow().tag_name(*n).is_some() && seen.insert(*n));
    Ok((out, in_target))
}

/// `offsetLeft` / `offsetTop`: the border box from the padding edge of the
/// `offsetParent` (E105-M3b; from the page's corner without one, or when that
/// is a static `<body>`).
fn offsets(ctx: &mut Context, id: NodeId) -> JsResult<(f32, f32)> {
    let rects = rects_of(ctx, id, Dimensions::border_box, false)?;
    let Some(&rect) = rects.first() else {
        return Ok((0.0, 0.0));
    };
    let parent = offset_parent(ctx, id)?;
    let body = body_id(&super::doc_state_shared(ctx)?.borrow());
    let from = with_tree(ctx, |root, styled| {
        let b = box_for(root, parent?)?;
        let page = parent == body && b.style(styled)?.position == Position::Static;
        (!page).then(|| b.dimensions().padding_box())
    })?;
    // E108-M8: a fixed box is where it is in the window.
    let pinned = with_tree(ctx, |_, styled| {
        parent.is_none() && styled.get(id).is_some_and(|s| s.position == Position::Fixed)
    })?;
    let scroll = ctx.realm().host_defined().get::<DomState>().map(|s| s.view.scroll.get());
    let scroll = scroll.filter(|_| pinned).unwrap_or_default();
    let from = from.unwrap_or(Rect { x: scroll.0, y: scroll.1, ..Rect::default() });
    Ok((rect.x - from.x, rect.y - from.y))
}

/// CSSOM View: the nearest ancestor that is positioned or transformed, the `<body>` or — for a
/// static element — a table or table cell; none for `<body>`, the root, a
/// `position: fixed` element or one without a box.
fn offset_parent(ctx: &mut Context, id: NodeId) -> JsResult<Option<NodeId>> {
    let shared = super::doc_state_shared(ctx)?;
    if is_root(ctx, id) || body_id(&shared.borrow()) == Some(id) {
        return Ok(None);
    }
    // E207-M4: an empty inline element has no box, but a place.
    let there = !rects_of(ctx, id, Dimensions::border_box, false)?.is_empty();
    with_tree(ctx, |root, styled| {
        let position = |n| styled.get(n).map_or(Position::Static, |s| s.position);
        if !there {
            return None;
        }
        let doc = shared.borrow();
        // E227-M6: what is in the top layer is in the page alone.
        if doc.is_popover_open(id) || doc.is_modal(id) {
            return None;
        }
        let fixed = position(id) == Position::Fixed;
        // E230-M3: what it is in is that in the flat tree, but those of a shadow tree that
        // it is not in are not told.
        let parent = |n| {
            let up = doc.flat_parent(n);
            up.or_else(|| doc.parent(n)).filter(|_| n != doc.root())
        };
        let hidden = |n| {
            let root = doc.enclosing_shadow_root(n);
            let mut around = std::iter::successors(Some(id), |&n| doc.enclosing_shadow_root(n).and_then(|r| doc.parent(r)));
            root.is_some() && !around.any(|n| doc.enclosing_shadow_root(n) == root)
        };
        let holds_fixed = |n| Some(n) != root_of(&doc) && box_for(root, n).is_some_and(|b| b.holds(styled).1);
        let held = |n| std::iter::successors(parent(n), |&n| parent(n)).find(|&n| holds_fixed(n));
        // (Fixed in the window.)
        let (fixed, holder) = (fixed, fixed.then(|| held(id)).flatten());
        if fixed && holder.is_none() {
            return None;
        }
        let fixed = holder.is_some_and(|n| !hidden(n));
        let mut up = parent(id);
        // E207-M4: `<body>` elements have none, where they are.
        if doc.tag_name(id) == Some("body") && !doc.has_own_namespace(id) {
            return None;
        }
        while let Some(n) = up {
            if hidden(n) {
                if position(n) == Position::Fixed && held(n).is_none() {
                    return None;
                }
                up = parent(n);
                continue;
            }
            let table = matches!(doc.tag_name(n), Some("td" | "th" | "table"));
            let transformed = || box_for(root, n).is_some_and(|b| b.holds(styled).0);
            // What is fixed is in what holds that, if anything does.
            if fixed {
                if holds_fixed(n) {
                    return Some(n);
                }
                up = parent(n);
                continue;
            }
            if position(n) != Position::Static
                || transformed()
                || doc.tag_name(n) == Some("body")
                || table && position(id) == Position::Static
            {
                return Some(n);
            }
            up = parent(n);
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
