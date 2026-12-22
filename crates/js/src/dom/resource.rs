//! E108-M1: what `<img>` and `<link>` load, as scripts see it: the `load` /
//! `error` events, `img.complete`, `naturalWidth`, `decode()`, and the image
//! sizes the scripts' layout uses. The pixels and the rules themselves are the
//! paint crate's, which fetches through the same caching loader.
//!
//! An element's load is queued when it gets its URL: by the parser
//! ([`scan`]), by an attribute ([`attribute_set`]) or by insertion
//! ([`inserted`]). It runs as a task, before the window's `load` event while
//! the document loads.
// shortcut: `loading=lazy` loads like any other image.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
#[cfg(feature = "canvas")]
use std::sync::Arc;

use boa_engine::{Context, JsObject, JsResult, JsValue, NativeFunction};
#[cfg(feature = "canvas")]
use starfish_dom::CanvasImage;
use starfish_dom::{Document, NodeId};
use starfish_layout::{ImageSource, NaturalSize};
use starfish_net::{ResourceLoader, Url};

use super::{DomState, NodeHandle};

/// How the paint crate reads the size of an image: `None` if it is broken.
pub type ImageSizer = fn(&Url, &dyn ResourceLoader) -> Option<NaturalSize>;

thread_local! {
    static SIZER: Cell<Option<ImageSizer>> = const { Cell::new(None) };
}

/// What measures images for the scripts that start from now on (per thread).
/// Without one, an image that was fetched has no size.
pub fn set_image_sizer(f: ImageSizer) {
    SIZER.set(Some(f));
}

/// E149-M6: the size of an image file, in pixels; `None`: it is broken, or not made of
/// pixels.
#[cfg(feature = "canvas")]
pub(crate) fn size_of_file(bytes: &[u8]) -> Option<(u32, u32)> {
    struct File<'a>(&'a [u8]);
    impl ResourceLoader for File<'_> {
        fn fetch(&self, _: &Url) -> Result<starfish_net::Resource, starfish_net::LoadError> {
            Ok(starfish_net::Resource {
                bytes: self.0.to_vec(),
                content_type: None,
                final_url: None,
                headers: Vec::new(),
            })
        }
    }
    if bytes.trim_ascii_start().starts_with(b"<") {
        return None;
    }
    let size = SIZER.get()?(&Url::parse("file:///").ok()?, &File(bytes))?;
    Some((size.width? as u32, size.height? as u32))
}

/// One element's current load.
#[derive(Default, Clone)]
struct Load {
    /// What it loads, as written in the document.
    source: String,
    /// The load a queued task belongs to; an older one is dropped.
    turn: u32,
    /// `None` while it runs, then whether it worked.
    done: Option<bool>,
}

/// Per-context state (in `DomState`). Plain data.
#[derive(Default)]
pub(crate) struct Resources {
    loads: RefCell<HashMap<u32, Load>>,
    pending: RefCell<VecDeque<(NodeId, u32)>>,
    /// E143-M10: by document and element.
    #[cfg(feature = "canvas")]
    drawn: RefCell<HashMap<(usize, u32), Drawn>>,
    /// E143-M10: what [`cors`] gave for a URL, with or without cookies.
    #[cfg(feature = "canvas")]
    cors: RefCell<HashMap<(Url, bool), Option<Arc<CanvasImage>>>>,
    /// The sizes of the images loaded so far, by URL.
    sizes: RefCell<HashMap<Url, NaturalSize>>,
}

/// The images scripts loaded, for the scripts' layout: as in a browser, one
/// that has not loaded yet has no size.
pub(crate) struct Images<'a>(pub &'a DomState);

impl ImageSource for Images<'_> {
    fn intrinsic_size(&self, src: &str) -> Option<(f32, f32)> {
        self.natural_size(src).map(NaturalSize::concrete)
    }

    fn natural_size(&self, src: &str) -> Option<NaturalSize> {
        let sizes = self.0.resources.sizes.borrow();
        if sizes.is_empty() {
            return None;
        }
        sizes.get(&self.0.document_base().join(src).ok()?).copied()
    }
}

fn with<R>(ctx: &Context, f: impl FnOnce(&DomState) -> R) -> Option<R> {
    ctx.realm().host_defined().get::<DomState>().map(f)
}

/// What the element `id` loads: the image of an `<img>` (with `srcset` and
/// `<picture>`), the `href` of a `<link>` in the document.
fn source(state: &DomState, id: NodeId) -> Option<String> {
    let doc = state.doc.borrow();
    match doc.tag_name(id)? {
        _ if doc.is_image(id) => starfish_layout::resolve_img_src(
            &doc,
            id,
            state.viewport.get(),
            starfish_layout::DEVICE_PIXEL_RATIO,
        )
        .or_else(|| doc.get_attribute(id, "src").map(str::to_string)),
        "link" => {
            let rel = doc.get_attribute(id, "rel")?.to_ascii_lowercase();
            let css = doc.get_attribute(id, "type").is_none_or(|t| {
                t.trim().is_empty() || t.trim().eq_ignore_ascii_case("text/css")
            });
            let loads = |r: &str| matches!(r, "stylesheet" | "preload" | "modulepreload");
            if !rel.split_ascii_whitespace().any(loads)
                || doc.get_attribute(id, "disabled").is_some()
                || rel == "stylesheet" && !css // E143-M7
                || !super::script::connected(&doc, id)
            {
                return None;
            }
            doc.get_attribute(id, "href").map(str::to_string)
        }
        _ => None,
    }
}

/// E143-M1, M2: an element `tell` is for.
fn hooked(doc: &Document, id: NodeId) -> bool {
    match doc.tag_name(id) {
        Some("details") => doc.get_attribute(id, "open").is_some(),
        tag => matches!(tag, Some("video" | "audio" | "source" | "track")),
    }
}

/// `id` may have something new to load. With `again`, also what it has.
fn start(ctx: &mut Context, id: NodeId, again: bool, task: bool) {
    if with(ctx, |s| hooked(&s.doc.borrow(), id)) == Some(true) {
        return tell(ctx, id);
    }
    let queued = with(ctx, |state| {
        let source = source(state, id);
        let mut loads = state.resources.loads.borrow_mut();
        let Some(source) = source else {
            loads.remove(&id.index());
            return false;
        };
        let load = loads.entry(id.index()).or_default();
        if load.turn > 0 && !again && load.source == source {
            return false;
        }
        static TURNS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(1);
        let turn = TURNS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        *load = Load { source, turn, done: None };
        state.resources.pending.borrow_mut().push_back((id, turn));
        true
    });
    if task && queued == Some(true) {
        // As `script::prepare`: one task per load, each runs the oldest one.
        let task = NativeFunction::from_fn_ptr(|_, _, ctx| {
            run_next(ctx);
            Ok(JsValue::undefined())
        })
        .to_js_function(ctx.realm());
        super::timer::enqueue(ctx, JsObject::from(task), 0, None, false, &[]);
    }
}

/// The elements of the subtrees of `roots` that load something.
fn loading(doc: &Document, roots: &[NodeId]) -> Vec<NodeId> {
    let mut found = Vec::new();
    let mut stack: Vec<NodeId> = roots.iter().rev().copied().collect();
    while let Some(n) = stack.pop() {
        if doc.is_image(n) || doc.tag_name(n) == Some("link") || hooked(doc, n) {
            found.push(n);
        }
        stack.extend(doc.children(n).into_iter().rev());
    }
    found
}

/// E143-M1: an open `<details>` came into a tree (html.js queues its `toggle`).
/// E143-M2: or an element media.js cares for.
fn tell(ctx: &mut Context, id: NodeId) {
    let hook = with(ctx, |s| s.toggle_hook.borrow().clone()).flatten();
    if let (Some(hook), Ok(el)) = (hook, super::wrap_node(id, ctx)) {
        let _ = hook.call(&JsValue::undefined(), &[el.into()], ctx);
    }
}

/// E143-M1: `DOMParser` made the document `root`, which loads nothing.
pub(crate) fn parsed(ctx: &mut Context, root: NodeId) {
    let found = with(ctx, |s| {
        let doc = s.doc.borrow();
        let mut found = loading(&doc, &[root]);
        found.retain(|&n| doc.tag_name(n) == Some("details"));
        found
    });
    for id in found.unwrap_or_default() {
        tell(ctx, id);
    }
}

/// The document was parsed: queue what its elements load. [`run_pending`]
/// runs the loads before the window's `load` event.
pub(crate) fn scan(ctx: &mut Context) {
    let found = with(ctx, |s| {
        let doc = s.doc.borrow();
        loading(&doc, &[doc.root()])
    });
    for id in found.unwrap_or_default() {
        start(ctx, id, false, false);
    }
}

/// `added` were put into the tree by a DOM or a markup insertion API.
pub(crate) fn inserted(ctx: &mut Context, added: &[NodeId]) {
    crate::frames::inserted(ctx, added); // E143-M6
    let found = with(ctx, |s| loading(&s.doc.borrow(), added));
    for id in found.unwrap_or_default() {
        start(ctx, id, false, true);
    }
}

/// An attribute of `id` was set or removed.
pub(crate) fn attribute_set(ctx: &mut Context, id: NodeId, name: &str) {
    let tag = with(ctx, |s| match (s.doc.borrow().tag_name(id), name) {
        (Some("img" | "input"), "src") => Some(true), // also the same one again
        (Some("input"), "type") => Some(false), // E143-M1
        (Some("img"), "srcset" | "sizes") | (Some("link"), "href" | "rel" | "disabled") => {
            Some(false)
        }
        _ => None,
    });
    if let Some(again) = tag.flatten() {
        start(ctx, id, again, true);
    }
}

/// Run the oldest queued load and fire its event. `false`: nothing queued.
fn run_next(ctx: &mut Context) -> bool {
    let next = with(ctx, |s| s.resources.pending.borrow_mut().pop_front()).flatten();
    let Some((id, turn)) = next else {
        return false;
    };
    let current = with(ctx, |s| {
        let loads = s.resources.loads.borrow();
        let load = loads.get(&id.index()).filter(|l| l.turn == turn)?;
        let image = s.doc.borrow().is_image(id);
        let source = Some(load.source.trim()).filter(|s| !s.is_empty());
        Some((image, source.and_then(|src| s.document_base().join(src).ok())))
    });
    let Some((image, url)) = current.flatten() else {
        return true; // another URL was set, or the element left
    };
    let directive = if image { "img-src" } else { "style-src" };
    let url = url.filter(|u| super::csp::allows_url(ctx, directive, u, Some(id)));
    // E143-M10: an image with `crossorigin` is asked for as such, once.
    #[cfg(feature = "canvas")]
    if let (true, Some(url), Some((loader, _))) = (image, &url, super::loader_and_base(ctx)) {
        let mode = with(ctx, |s| cors_mode(&s.doc.borrow(), id)).flatten();
        if let Some(mode) = mode.filter(|_| !loader.cached(url)) {
            cors(ctx, url, &mode, Some(id));
        }
    }
    let ok = match (url, super::loader_and_base(ctx)) {
        (Some(url), Some((loader, _))) => match (image, SIZER.get()) {
            (true, Some(sizer)) => match sizer(&url, loader) {
                Some(size) => {
                    with(ctx, |s| {
                        s.resources.sizes.borrow_mut().insert(url, size);
                        if let Some(s) = s.shown.borrow_mut().as_mut() {
                            s.resized();
                        }
                    });
                    true
                }
                None => false,
            },
            _ => loader.fetch(&url).is_ok(),
        },
        _ => false,
    };
    with(ctx, |s| {
        if let Some(load) = s.resources.loads.borrow_mut().get_mut(&id.index()) {
            load.done = Some(ok);
        }
    });
    super::script::fire(ctx, id, if ok { "load" } else { "error" });
    true
}

/// Run every queued load (bounded, as `script::run_pending`).
pub(crate) fn run_pending(ctx: &mut Context) {
    for _ in 0..10_000 {
        if !run_next(ctx) {
            break;
        }
        if let Err(e) = ctx.run_jobs() {
            super::script::record(ctx, format!("{e}"));
        }
    }
}

// --- HTMLImageElement ---

/// The load of `this` and, once it is there, the image's size.
fn state_of(this: &JsValue, ctx: &Context) -> JsResult<(Option<Load>, Option<(f32, f32)>)> {
    let id = NodeHandle::from_this(this)?.id;
    let found = with(ctx, |s| {
        let load = s.resources.loads.borrow().get(&id.index()).cloned();
        let size = load.as_ref().filter(|l| l.done == Some(true));
        let size = size.and_then(|l| Images(s).intrinsic_size(l.source.trim()));
        (load, size)
    });
    Ok(found.unwrap_or_default())
}

/// `complete`: nothing to load, or the load is over.
pub(crate) fn get_complete(this: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let (load, _) = state_of(this, ctx)?;
    if let Some(load) = load {
        return Ok((load.done.is_some() || load.source.is_empty()).into());
    }
    // Not seen yet: the parser's, while the first scripts run.
    let id = NodeHandle::from_this(this)?.id;
    Ok(with(ctx, |s| source(s, id).is_none()).unwrap_or(true).into())
}

pub(crate) fn get_natural_width(this: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    Ok(state_of(this, ctx)?.1.map_or(0, |s| s.0.round() as i32).into())
}

pub(crate) fn get_natural_height(this: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    Ok(state_of(this, ctx)?.1.map_or(0, |s| s.1.round() as i32).into())
}

pub(crate) fn get_current_src(this: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let (load, _) = state_of(this, ctx)?;
    let url = load.and_then(|l| {
        let base = with(ctx, DomState::document_base)?;
        base.join(l.source.trim()).ok().filter(|_| !l.source.is_empty())
    });
    Ok(boa_engine::JsString::from(url.as_ref().map_or("", |u| u.as_str())).into())
}

/// E143-M10: what `drawn` gave for an image element, and what for: its URL, its
/// `crossorigin` and its load (`Load::turn`).
#[cfg(feature = "canvas")]
struct Drawn {
    of: (Url, Option<String>, u32),
    image: Arc<CanvasImage>,
    tainted: bool,
}

/// E143-M10: the file of the image of `<img>` `h`, for a canvas, and whether the
/// canvas must not be read then: it is, or a redirect ended, at another origin,
/// unless the element asks for CORS and the server agrees. The answer is about
/// the very bytes that are drawn; what is not known taints. `None`: the page's
/// policy blocks it.
#[cfg(feature = "canvas")]
pub(crate) fn drawn(ctx: &mut Context, h: &NodeHandle) -> Option<(Arc<CanvasImage>, bool)> {
    // Another document of the page has a base URL and loads of its own.
    let realm = crate::frames::realm_with(ctx, &h.shared).unwrap_or(ctx.realm().clone());
    let found = realm.host_defined().get::<DomState>().and_then(|s| {
        let doc = h.shared.borrow();
        let ratio = starfish_layout::DEVICE_PIXEL_RATIO;
        let source = starfish_layout::resolve_img_src(&doc, h.id, s.viewport.get(), ratio)?;
        let source = source.trim();
        let url = Some(source).filter(|s| !s.is_empty());
        let url = url.and_then(|src| s.document_base().join(src).ok())?;
        let cors = cors_mode(&doc, h.id);
        let turn = s.resources.loads.borrow().get(&h.id.index()).map_or(0, |l| l.turn);
        Some((url, cors, turn))
    });
    let Some(of) = found else {
        return Some((CanvasImage::new(Vec::new()), false)); // draws nothing
    };
    let key = (std::rc::Rc::as_ptr(&h.shared) as usize, h.id.index());
    let known = with(ctx, |s| {
        let drawn = s.resources.drawn.borrow();
        let known = drawn.get(&key).filter(|d| d.of == of)?;
        Some((known.image.clone(), known.tainted))
    });
    if let Some(known) = known.flatten() {
        return Some(known);
    }
    let own = with(ctx, |s| std::rc::Rc::ptr_eq(&s.doc, &h.shared)) == Some(true);
    if !super::csp::allows_url(ctx, "img-src", &of.0, Some(h.id).filter(|_| own)) {
        return None;
    }
    let el = Some(h.id).filter(|_| own);
    let agreed = of.1.as_ref().and_then(|mode| cors(ctx, &of.0, mode, el));
    // (Nothing of a broken image is drawn.)
    let plain = |ctx: &mut Context| {
        let (bytes, clean) = file(ctx, &of.0).unwrap_or((Vec::new(), true));
        (CanvasImage::new(bytes), !clean)
    };
    let (image, tainted) = agreed.map_or_else(|| plain(ctx), |image| (image, false));
    with(ctx, |s| {
        let entry = Drawn { of, image: image.clone(), tainted };
        s.resources.drawn.borrow_mut().insert(key, entry);
    });
    Some((image, tainted))
}

/// The `crossorigin` of the element `id`.
#[cfg(feature = "canvas")]
fn cors_mode(doc: &Document, id: NodeId) -> Option<String> {
    doc.get_attribute(id, "crossorigin").map(str::to_ascii_lowercase)
}

/// The image at `url`, asked for with the `crossorigin` `mode`: one request for
/// all that ask so. `None`: a server refuses, or this is no request to one.
#[cfg(feature = "canvas")]
fn cors(ctx: &mut Context, url: &Url, mode: &str, el: Option<NodeId>) -> Option<Arc<CanvasImage>> {
    if !matches!(url.scheme(), "http" | "https") {
        return None;
    }
    let cookies = mode == "use-credentials";
    let key = (url.clone(), cookies);
    let known = with(ctx, |s| s.resources.cors.borrow().get(&key).cloned()).flatten();
    if let Some(known) = known {
        return known;
    }
    let (loader, _) = super::loader_and_base(ctx)?;
    let res = fetch_cors(ctx, url, Some(cookies), "img-src", el);
    let image = res.map(|res| {
        let image = CanvasImage::new(res.body.clone());
        if !loader.cached(url) {
            let content_type = res.headers.iter().find(|(n, _)| n == "content-type");
            let resource = starfish_net::Resource {
                bytes: res.body,
                content_type: content_type.map(|(_, v)| v.clone()),
                final_url: Some(res.url),
                headers: res.headers,
            };
            loader.keep(url, resource); // what the page shows
        }
        image
    });
    with(ctx, |s| s.resources.cors.borrow_mut().insert(key, image.clone()));
    image
}

/// E143-M10: `starfish_net::fetch_cors` for this document, whose policy is asked
/// about `directive` for the element `el`.
pub(super) fn fetch_cors(
    ctx: &mut Context,
    url: &Url,
    cors: Option<bool>,
    directive: &str,
    el: Option<NodeId>,
) -> Option<starfish_net::NetResponse> {
    let origin = crate::frames::own_origin(ctx);
    let page = with(ctx, |s| s.current_url.borrow().clone())?;
    let (loader, _) = super::loader_and_base(ctx)?;
    let ask = starfish_net::CorsRequest { origin: &origin, page: &page, cors };
    let mut allowed = |u: &Url| super::csp::allows_url(ctx, directive, u, el);
    starfish_net::fetch_cors(loader, url, &ask, &mut allowed)
}

/// Whether `url` is of this document's origin.
pub(super) fn same_origin(ctx: &Context, url: &Url) -> bool {
    let origin = crate::frames::own_origin(ctx);
    match url.scheme() {
        "data" => true,
        "blob" if url.path().starts_with("null/") => true, // an opaque origin's own
        "file" => with(ctx, |s| s.current_url.borrow().scheme() == "file") == Some(true),
        _ => origin != "null" && url.origin().ascii_serialization() == origin,
    }
}

/// The bytes of the image at `url`, as the page shows it, and whether this document
/// may read them.
#[cfg(feature = "canvas")]
fn file(ctx: &mut Context, url: &Url) -> Option<(Vec<u8>, bool)> {
    let (loader, _) = super::loader_and_base(ctx)?;
    let res = loader.fetch(url).ok()?;
    let last = res.final_url.as_ref().unwrap_or(url);
    let clean = same_origin(ctx, url) && same_origin(ctx, last);
    Some((res.bytes, clean))
}

/// `width` / `height`: as rendered, else the image's own.
fn used_size(this: &JsValue, ctx: &mut Context) -> JsResult<(f32, f32)> {
    let id = NodeHandle::from_this(this)?.id;
    let connected = with(ctx, |s| super::script::connected(&s.doc.borrow(), id)) == Some(true);
    let rendered = if connected { super::geometry::content_size(ctx, id)? } else { None };
    Ok(rendered.or(state_of(this, ctx)?.1).unwrap_or_default())
}

pub(crate) fn get_width(this: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    Ok((used_size(this, ctx)?.0.round() as i32).into())
}

pub(crate) fn get_height(this: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    Ok((used_size(this, ctx)?.1.round() as i32).into())
}

fn set_dim(this: &JsValue, a: &[JsValue], ctx: &mut Context, name: &str) -> JsResult<JsValue> {
    let n = a.first().cloned().unwrap_or_default().to_u32(ctx)?;
    super::members::attr_set(this, name, Some(&n.to_string()), ctx)
}

pub(crate) fn set_width(this: &JsValue, a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    set_dim(this, a, ctx, "width")
}

pub(crate) fn set_height(this: &JsValue, a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    set_dim(this, a, ctx, "height")
}
