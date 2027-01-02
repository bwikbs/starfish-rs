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
use starfish_net::{LoadError, Resource, ResourceLoader, Ticket, Url};

#[cfg(feature = "canvas")]
use super::csp::Refused;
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

/// E235-M1: for the workers of this thread.
#[cfg(all(feature = "canvas", feature = "workers"))]
pub(crate) fn image_sizer() -> Option<ImageSizer> {
    SIZER.get()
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
    /// (E162-M2: with what it waits for; [`poll`] runs it then. `None`: a timer does.)
    pending: RefCell<VecDeque<(NodeId, u32, Option<Ticket>)>>,
    /// E143-M10: by document and element.
    #[cfg(feature = "canvas")]
    drawn: RefCell<HashMap<(usize, u32), Drawn>>,
    /// The sizes of the images loaded so far, by URL.
    sizes: RefCell<HashMap<Url, NaturalSize>>,
    /// E160-M1: those that came to nothing.
    missing: RefCell<std::collections::HashSet<Url>>,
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
        let (file, _) = starfish_layout::image_file(src);
        let size = sizes.get(&self.0.document_base().join(file).ok()?)?;
        Some(starfish_layout::at_density(src, *size))
    }

    fn missing(&self, src: &str) -> bool {
        let (src, _) = starfish_layout::image_file(src);
        let url = self.0.document_base().join(src);
        url.is_ok_and(|url| self.0.resources.missing.borrow().contains(&url))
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
        // E215-M3
        "embed" | "object" if super::script::connected(&doc, id) => {
            starfish_layout::embedded_image(&doc, id).map(str::to_string)
        }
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
        // E231-M6: it loads nothing itself, but says that it is there.
        // shortcut: not again when its text changes; do that when a page waits for it.
        "style" => {
            let css = doc.get_attribute(id, "type").is_none_or(|t| t.is_empty() || t.eq_ignore_ascii_case("text/css"));
            (css && super::script::connected(&doc, id)).then(String::new)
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
            return None;
        };
        let load = loads.entry(id.index()).or_default();
        if load.turn > 0 && !again && load.source == source {
            return None;
        }
        static TURNS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(1);
        let turn = TURNS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        *load = Load { source, turn, done: None };
        Some(turn)
    });
    let Some(turn) = queued.flatten() else { return };
    let module = with(ctx, |s| crate::collect::preloads_module(&s.doc.borrow(), id)) == Some(true);
    let ticket = wanted(ctx, id, turn).filter(|_| !module).and_then(|w| {
        super::csp::start(ctx, Some(id), &w.asks, (w.directive, &w.url?))
    });
    let waits = ticket.is_some();
    with(ctx, |s| s.resources.pending.borrow_mut().push_back((id, turn, ticket)));
    if task && !waits {
        // As `script::prepare`: one task per load, each runs the oldest one.
        let task = NativeFunction::from_fn_ptr(|_, _, ctx| {
            run_next(ctx, Some(false));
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
        if doc.is_image(n) || matches!(doc.tag_name(n), Some("link" | "style" | "embed" | "object")) || hooked(doc, n) {
            found.push(n);
        }
        stack.extend(doc.children(n).into_iter().rev());
        stack.extend(doc.shadow_root(n)); // E230-M2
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
    let found = with(ctx, |s| {
        s.doc.borrow_mut().prefer_sheet(added); // E231-M3
        let doc = s.doc.borrow();
        loading(&doc, added).into_iter().map(|id| (id, doc.tag_name(id) == Some("style"))).collect::<Vec<_>>()
    });
    for (id, again) in found.unwrap_or_default() {
        start(ctx, id, again, true);
    }
}

/// An attribute of `id` was set or removed.
pub(crate) fn attribute_set(ctx: &mut Context, id: NodeId, name: &str) {
    if name == "disabled" {
        // E231-M3: a `<link>` is "explicitly enabled" when it loses the attribute.
        with(ctx, |s| {
            let mut doc = s.doc.borrow_mut();
            if doc.tag_name(id) == Some("link") && doc.get_attribute(id, name).is_none() {
                let mut cssom = doc.cssom().clone();
                cssom.disabled.remove(&id);
                cssom.enabled.insert(id);
                doc.set_cssom(cssom);
            }
        });
    }
    let tag = with(ctx, |s| match (s.doc.borrow().tag_name(id), name) {
        (Some("img" | "input"), "src") => Some(true), // also the same one again
        (Some("input"), "type") => Some(false), // E143-M1
        (Some("embed"), "src" | "type") | (Some("object"), "data" | "type") => Some(false), // E215-M3
        (Some("img"), "srcset" | "sizes") | (Some("link"), "href" | "rel" | "disabled") => {
            Some(false)
        }
        _ => None,
    });
    if let Some(again) = tag.flatten() {
        start(ctx, id, again, true);
    }
}

/// E145-M3: an image that is there already, for [`ImageSizer`].
struct Fetched(Resource);

impl ResourceLoader for Fetched {
    fn fetch(&self, _url: &Url) -> Result<Resource, LoadError> {
        Ok(self.0.clone())
    }
}

/// What a queued load asks for.
struct Wanted {
    image: bool,
    sheet: bool,
    url: Option<Url>,
    directive: &'static str,
    asks: super::csp::Asks,
}

/// `None`: another URL was set, or the element left.
fn wanted(ctx: &Context, id: NodeId, turn: u32) -> Option<Wanted> {
    let found = with(ctx, |s| {
        let url = {
            let loads = s.resources.loads.borrow();
            let load = loads.get(&id.index()).filter(|l| l.turn == turn)?;
            let source = Some(load.source.trim()).filter(|s| !s.is_empty());
            source.and_then(|src| s.document_base().join(src).ok())
        };
        let doc = s.doc.borrow();
        // E231-M8: a sheet that was taken out meanwhile.
        if super::sheets::is_sheet(&doc, id) && !super::script::connected(&doc, id) {
            return None;
        }
        let embedded = matches!(doc.tag_name(id), Some("embed" | "object"));
        let image = doc.is_image(id) || embedded;
        // E152-M3: what is preloaded falls under what it is loaded for, and is there then.
        let rel = doc.get_attribute(id, "rel").unwrap_or_default().to_ascii_lowercase();
        let word = |w| rel.split_ascii_whitespace().any(|r| r == w);
        let kind = doc.get_attribute(id, "as").unwrap_or_default().to_ascii_lowercase();
        let directive = match kind.as_str() {
            _ if embedded => "object-src",
            _ if image => "img-src",
            _ if word("stylesheet") => "style-src",
            "font" => "font-src",
            "script" => "script-src",
            "image" => "img-src",
            "fetch" => "connect-src",
            _ => "style-src",
        };
        // E145-M3: by its `crossorigin` and `integrity`, on every redirect. A sheet
        // needs its type with `nosniff`.
        let (sheet, asks) = (super::sheets::is_sheet(&doc, id), super::csp::asks(&doc, id));
        Some(Wanted { image, sheet, url, directive, asks })
    });
    found.flatten()
}

/// E231-M8: whether one of the sheets that the sheet `css` of element `id` imports is not there.
// shortcut: not those that these import; look further when a page waits for one.
fn import_fails(ctx: &mut Context, id: NodeId, css: &[u8], base: &Url) -> bool {
    let css = String::from_utf8_lossy(css);
    if !css.to_ascii_lowercase().contains("@import") {
        return false;
    }
    starfish_css::parse_stylesheet(&css).imports.iter().any(|import| {
        let Ok(url) = base.join(import.url.trim()) else { return true };
        match super::csp::load(ctx, Some(id), &Default::default(), ("style-src", &url), false) {
            Ok((res, _)) => with(ctx, |s| super::sheets::refused(&s.doc.borrow(), &url, &res)) == Some(true),
            Err(_) => true,
        }
    })
}

/// Run the oldest queued load and fire its event. `false`: nothing queued.
/// (E162-M2: the oldest that is there; `waited` as for `script::run_next`.)
fn run_next(ctx: &mut Context, waited: Option<bool>) -> bool {
    let next = with(ctx, |s| {
        let mut pending = s.resources.pending.borrow_mut();
        let mine = |t: &Option<Ticket>| waited.is_none_or(|w| t.is_some() == w);
        let come = |t: &Option<Ticket>| t.as_ref().is_none_or(Ticket::is_done);
        let at = pending.iter().position(|(_, _, t)| come(t) && mine(t))?;
        pending.remove(at)
    });
    let Some((id, turn, _)) = next.flatten() else {
        return false;
    };
    let Some(Wanted { image, sheet, url, directive, asks }) = wanted(ctx, id, turn) else {
        return true;
    };
    let text = with(ctx, |s| {
        let doc = s.doc.borrow();
        (doc.tag_name(id) == Some("style")).then(|| (super::sheets::source_of(&doc, id), s.document_base()))
    });
    if let Some((css, base)) = text.flatten() {
        let ok = !import_fails(ctx, id, css.as_bytes(), &base);
        super::script::fire(ctx, id, if ok { "load" } else { "error" });
        return true;
    }
    // E147-M5: a module goes into the module map.
    let modules = with(ctx, |s| {
        let pending = s.resources.pending.borrow();
        let queued = [id].into_iter().chain(pending.iter().map(|(id, _, _)| *id));
        let doc = s.doc.borrow();
        queued.filter(|&id| crate::collect::preloads_module(&doc, id)).collect::<Vec<_>>()
    });
    if let Some(all) = modules.filter(|all| all.first() == Some(&id)) {
        let ok = super::module::preload(ctx, &all)[0]; // the others are there then, too
        super::script::fire(ctx, id, if ok { "load" } else { "error" });
        return true;
    }
    let asked = url.clone().filter(|_| image);
    let got = url.and_then(|url| {
        let (res, _) = super::csp::load(ctx, Some(id), &asks, (directive, &url), true).ok()?;
        let refused = sheet && with(ctx, |s| super::sheets::refused(&s.doc.borrow(), &url, &res)) == Some(true);
        let refused = refused || sheet && import_fails(ctx, id, &res.bytes, res.final_url.as_ref().unwrap_or(&url));
        (!refused).then_some((url, res))
    });
    let ok = match got {
        Some((url, res)) => match (image, SIZER.get()) {
            (true, Some(sizer)) => match sizer(&url, &Fetched(res)) {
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
            _ => true,
        },
        None => false,
    };
    with(ctx, |s| {
        // (Again in the scripts' layout: it may come, or be gone, this time.)
        let mut missing = s.resources.missing.borrow_mut();
        let changed = asked.is_some_and(|url| if ok { missing.remove(&url) } else { missing.insert(url) });
        if let Some(s) = s.shown.borrow_mut().as_mut().filter(|_| changed) {
            s.resized();
        }
    });
    with(ctx, |s| {
        if let Some(load) = s.resources.loads.borrow_mut().get_mut(&id.index()) {
            load.done = Some(ok);
        }
    });
    super::script::fire(ctx, id, if ok { "load" } else { "error" });
    true
}

/// E162-M3: does one hold up the `load` event of the document?
pub(crate) fn loads(s: &DomState) -> bool {
    !s.resources.pending.borrow().is_empty()
}

/// E162-M2: a task for each load that is over, and whether any is waited for.
pub(crate) fn poll(ctx: &Context) -> (Vec<crate::tasks::Task>, bool) {
    let (n, live) = with(ctx, |s| {
        let pending = s.resources.pending.borrow();
        let mut tickets = pending.iter().filter_map(|(_, _, t)| t.as_ref());
        (tickets.clone().filter(|t| t.is_done()).count(), tickets.next().is_some())
    })
    .unwrap_or_default();
    let run = |ctx: &mut Context| {
        run_next(ctx, Some(true));
    };
    ((0..n).map(|_| Box::new(run) as crate::tasks::Task).collect(), live)
}

/// Run every queued load that is there (bounded, as `script::run_pending`).
pub(crate) fn run_pending(ctx: &mut Context) {
    for _ in 0..10_000 {
        if !run_next(ctx, None) {
            break;
        }
        crate::run_jobs(ctx, super::script::record_throw); // E150-M8
    }
}

// --- HTMLImageElement ---

/// The load of `this` and, once it is there, the image's size.
fn state_of(this: &JsValue, ctx: &Context) -> JsResult<(Option<Load>, Option<(f32, f32)>)> {
    let id = NodeHandle::from_this(this)?.id;
    let found = with(ctx, |s| {
        let load = s.resources.loads.borrow().get(&id.index()).cloned();
        let size = load.as_ref().filter(|l| l.done == Some(true));
        let size = size.and_then(|l| Images(s).natural_size(l.source.trim())).map(|size| {
            let key = starfish_layout::image_key(&s.doc.borrow(), id, s.viewport.get()); // E215-M6
            starfish_layout::at_density(&key.unwrap_or_default(), size).concrete()
        });
        (load, size)
    });
    Ok(found.unwrap_or_default())
}

/// E235-M2: `None`: no image is there yet; else whether it is a whole one.
#[cfg(feature = "canvas")]
pub(crate) fn loaded(img: &JsValue, ctx: &Context) -> JsResult<Option<bool>> {
    let (load, size) = state_of(img, ctx)?;
    Ok(load.filter(|l| !l.source.is_empty()).and_then(|l| l.done).map(|done| done && size.is_some()))
}

/// E235-M2: the size of a loaded image.
#[cfg(feature = "canvas")]
pub(crate) fn size_of(img: &JsValue, ctx: &Context) -> Option<(f32, f32)> {
    state_of(img, ctx).ok()?.1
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
        let cors = doc.get_attribute(h.id, "crossorigin").map(str::to_ascii_lowercase);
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
    let el = Some(h.id).filter(|_| own);
    // E145-M3: the rules for what an element loads, on every redirect.
    let asks = [None, of.1.clone(), None];
    let (image, tainted) = match super::csp::load(ctx, el, &asks, ("img-src", &of.0), true) {
        Ok((res, readable)) => (CanvasImage::new(res.bytes), !readable),
        Err(Refused::Policy) => return None,
        Err(_) => (CanvasImage::new(Vec::new()), false), // broken: it draws nothing
    };
    with(ctx, |s| {
        let entry = Drawn { of, image: image.clone(), tainted };
        s.resources.drawn.borrow_mut().insert(key, entry);
    });
    Some((image, tainted))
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
