//! E99-M1: child frames — the documents `<iframe>` elements load. A [`Page`]
//! keeps one [`ChildFrame`] per iframe element of its document; each is a
//! whole page (its own DOM, sheets, images and nested frames) sharing the
//! parent's loader.
//!
//! E99-M2: a render loads the child of every iframe box (`render_children`),
//! renders it at the width of the box's content box and files the visible
//! pixels in the parent's image store under `frame_key`; `emit_embed` blits
//! them, so the element's transform, opacity, clips and scroll apply as to
//! an `<img>`. See `docs/design/E99-M2.md`.
//!
//! E99-M5: input. A page names the nodes of its frames' documents with
//! handles (`Handles`): `NodeId`s above every real one, which the page's
//! `PageInfo` lists (the frames' hit boxes, scrollers, links and caret in
//! the page's own space — `hits`, `merge`) and which every `Page` entry
//! point taking a node forwards to the frame's page (`with`, `peek`) — or,
//! for an event in a frame the page's script context owns, to that frame's
//! realm (`realm`). See `docs/design/E99-M5.md`.

#[cfg(not(feature = "js"))] // E104-M5
use crate::nojs as starfish_js;
use std::collections::HashMap;

use starfish_dom::{Document, Interaction, NodeId};
use starfish_layout::{BoxKind, BoxStyleRef, LayoutBox, Rect};
use starfish_net::csp::{sandbox_policies, Asker, Csp};
use starfish_net::{Resource, ResourceLoader, Url};
use starfish_style::{MediaPrefs, StyledTree};
use tiny_skia::Pixmap;

use crate::image_store::{DecodedImage, ImageStore};
use crate::{Page, PageInfo, Space, Submission};

/// Frames nested deeper than this stay empty.
const MAX_DEPTH: usize = 8;

/// One `<iframe>`'s nested document.
pub(crate) struct ChildFrame<'a> {
    /// The nested document as a page of its own.
    pub page: Page<'a>,
    /// The size it was last rendered for: the iframe's content box (CSS px).
    pub viewport: (f32, f32),
    /// Its origin, serialized (`"null"` for an opaque one: `data:`, `file:`,
    /// a refused frame) — what cross-frame script access is checked against.
    /// `about:blank` and `srcdoc` frames have their parent's.
    /// E99-M5: opaque too for a sandbox without `allow-same-origin`.
    #[allow(dead_code)] // the tests read it; the script side has its own
    pub origin: String,
    /// E99-M2: how far the document is scrolled inside the box (CSS px);
    /// E99-M5: the wheel moves it (`scroll`).
    pub scroll: (f32, f32),
    /// E99-M5: its last render's `PageInfo` (in its own page space) and
    /// page height.
    info: PageInfo,
    height: f32,
    /// E99-M5: where the parent's last render put it: the content box in
    /// the parent's layout and the space that box is painted in.
    place: Option<(Rect, Space)>,
    /// E99-M5: the interaction state the parent last gave it.
    given: Interaction,
    /// What it was made from; another source replaces the frame.
    source: Source,
    /// The (viewport, scroll) its pixels in the parent's image store were
    /// rendered for; `None`: not painted yet.
    shown: Option<((f32, f32), (f32, f32))>,
    /// A render `changed` made ahead of the parent's.
    pending: Option<(Pixmap, PageInfo)>,
    /// `PageInfo::animated` of its last render.
    animated: bool,
}

/// Where a child frame's document comes from.
#[derive(PartialEq)]
enum Source {
    /// The script side loaded it (`FrameSnapshot`), at this URL; E99-M5:
    /// and which document it is (`identity`), so a reload at the same URL
    /// is another source.
    Snapshot(Url, usize),
    /// The render loads it from the element's `srcdoc` / `src`.
    Attrs(Option<String>, Option<String>),
}

/// The `<iframe>` boxes of a laid-out tree with their content boxes in the
/// tree's own coordinates (no scroll offset or transform applied): what the
/// parent tells each child frame its viewport is.
pub(crate) fn iframe_boxes(root: &LayoutBox, doc: &Document, out: &mut Vec<(NodeId, Rect)>) {
    if root.kind == BoxKind::Embed {
        if let BoxStyleRef::Node(id) = root.style {
            if doc.tag_name(id) == Some("iframe") {
                out.push((id, root.dimensions().content));
            }
        }
    }
    for child in &root.children {
        iframe_boxes(child, doc, out);
    }
}

/// E99-M5: which document a snapshot is of (0: not loaded yet). The child
/// page keeps the document alive (`Page::remote`), so the address is not
/// reused while it is compared.
fn identity(snap: &starfish_js::FrameSnapshot) -> usize {
    let live = snap.live.as_ref();
    live.map_or(0, |d| std::rc::Rc::as_ptr(d) as *const () as usize)
}

pub(crate) const FRAME_SCHEME: &str = "starfish-frame:";

/// The name a child frame's pixels have in its parent's image store.
pub(crate) fn frame_key(element: NodeId) -> String {
    format!("{FRAME_SCHEME}{}", element.index())
}

/// E99-M2: make sure every iframe box in `boxes` (of `page`'s document as
/// this frame renders it, `doc`) has its child frame, render the ones whose
/// pixels are not current and file them in `images` under `frame_key`.
/// Returns whether a child is animated.
// shortcut: a frame without a box (`display: none`) is dropped and loads
// again when it gets one, so its scripts do not run meanwhile; keep boxless
// frames once pages rely on hidden frames (E99-M3's snapshots already cover
// pages with scripts).
pub(crate) fn render_children<'a>(
    page: &Page<'a>,
    doc: &Document,
    styled: &StyledTree,
    boxes: &[(NodeId, Rect)],
    at_seconds: f32,
    images: &mut ImageStore<'_>,
) -> bool {
    let mut children = page.children.borrow_mut();
    children.retain(|id, _| boxes.iter().any(|(b, _)| b == id));
    let mut animated = false;
    for &(id, rect) in boxes {
        let snapshot = page.snapshots.iter().find(|s| s.element == id);
        let attr = |name| doc.get_attribute(id, name).map(str::to_string);
        let source = match snapshot {
            Some(s) => Source::Snapshot(s.url.clone(), identity(s)),
            None => Source::Attrs(attr("srcdoc"), attr("src")),
        };
        if children.get(&id).is_none_or(|c| c.source != source) {
            let (child, origin) = match (snapshot, &source) {
                (Some(s), _) => (from_snapshot(page, s), origin(&s.url, &page.chain)),
                (None, Source::Attrs(srcdoc, src)) => {
                    load(page, id, srcdoc.as_deref(), src.as_deref(), rect.width)
                }
                (None, Source::Snapshot(..)) => unreachable!("a snapshot source has a snapshot"),
            };
            let viewport = (rect.width, rect.height);
            children.insert(id, ChildFrame::new(child, viewport, origin, source));
        }
        let child = children.get_mut(&id).expect("inserted above");
        child.resize((rect.width, rect.height));
        child.place = None; // E99-M5: the hit walk says where it is painted
        // E149-M5: its canvas depends on it.
        let dark = styled.get(id).is_some_and(|s| s.dark);
        if child.page.dark.1.replace(dark) != dark {
            (child.shown, child.pending) = (None, None);
        }
        if rect.width < 1.0 || rect.height < 1.0 {
            child.shown = None; // nothing to paint
            continue;
        }
        let at = (child.viewport, child.scroll);
        let rows = Some(child.rows());
        let fresh = match child.pending.take() {
            Some(render) if child.shown == Some(at) => Some(render),
            _ if child.shown == Some(at) => {
                child.page.render_changed_rows(rect.width, at_seconds, rows)
            }
            // The box was resized (or the frame scrolled): the document
            // stays as loaded and is laid out for the new width.
            // shortcut: its scripts are not told (no `resize` event, no new
            // `innerWidth`); dispatch one when E99-M3 owns the frame's window.
            _ => Some(child.page.render_rows(rect.width, at_seconds, rows)),
        };
        if let Some((pixmap, info)) = fresh {
            let image = crop(&pixmap, child.scroll, child.viewport);
            images.put(&frame_key(id), image);
            (child.shown, child.animated) = (Some(at), info.animated);
            (child.info, child.height) = (info, pixmap.height() as f32); // E99-M5
        }
        animated |= child.animated;
    }
    animated
}

/// E99-M2: whether a painted child frame would render differently at
/// `at_seconds` (its clock moved an animation, its document changed), for a
/// parent whose own frame is still current; the new render is kept for the
/// `render_children` that follows.
// shortcut: the parent is then laid out and painted again in full; blit the
// frame's rows into the kept pixels if framed animations show up in profiles.
pub(crate) fn changed(page: &Page<'_>, at_seconds: f32) -> bool {
    let mut any = false;
    for child in page.children.borrow_mut().values_mut() {
        if child.shown.is_none() {
            continue;
        }
        if child.pending.is_none() {
            let (width, rows) = (child.viewport.0, Some(child.rows()));
            child.pending = child.page.render_changed_rows(width, at_seconds, rows);
        }
        // E99-M5: or the wheel scrolled it.
        any |= child.pending.is_some() || child.shown.is_some_and(|s| s.1 != child.scroll);
    }
    any
}

/// E99-M2: `Page::advance` for the child frames; whether one changed.
pub(crate) fn advance(page: &mut Page<'_>, seconds: f32) -> bool {
    let children = page.children.get_mut().values_mut();
    let changed = children.fold(false, |any, c| c.page.advance(seconds) | any);
    changed | requests(page) // E99-M5
}

/// E99-M2: take the frames of a live page from its script context again and
/// refresh the child pages built from them; whether a frame changed (the
/// page needs a render).
// shortcut: when one frame changed, the documents of all of them are copied;
// have the script side report per-frame versions if such pages lag.
pub(crate) fn resync(page: &mut Page<'_>) -> bool {
    let Some(session) = &page.session else {
        return false;
    };
    let Some((seen, snapshots)) = session.frames_since(page.frames_seen) else {
        return false; // E108-M3
    };
    page.frames_seen = seen;
    page.snapshots = snapshots;
    adopt(page)
}

/// Give the child pages built from `page.snapshots` their current documents.
fn adopt(page: &mut Page<'_>) -> bool {
    let mut changed = false;
    let children = page.children.get_mut();
    for snap in &page.snapshots {
        // A frame without a child page has no box (or the next render
        // builds it).
        let Some(child) = children.get_mut(&snap.element) else {
            continue;
        };
        if child.source != Source::Snapshot(snap.url.clone(), identity(snap)) {
            changed = true; // navigated: the next render replaces it
            continue;
        }
        // E99-M5: against the version the copy was taken at — the copy's own
        // moves with the interaction state. `sync` copies the live document
        // (keeping that state); a snapshot without one is the copy.
        if child.page.seen != snap.doc.mutation_version() {
            if child.page.remote.is_none() {
                child.page.doc = snap.doc.clone();
            }
            child.page.seen = snap.doc.mutation_version();
            child.page.sync();
            changed = true;
        }
        child.page.snapshots = snap.frames.clone();
        changed |= adopt(&mut child.page);
    }
    changed
}

impl<'a> ChildFrame<'a> {
    fn new(page: Page<'a>, viewport: (f32, f32), origin: String, source: Source) -> Self {
        let mut frame = ChildFrame {
            page,
            viewport: (0.0, 0.0),
            origin,
            scroll: (0.0, 0.0),
            info: PageInfo::default(),
            height: 0.0,
            place: None,
            given: Interaction::default(),
            source,
            shown: None,
            pending: None,
            animated: false,
        };
        frame.resize(viewport);
        frame
    }

    /// E105-M3b: the content box of the `<iframe>` is the frame's viewport.
    fn resize(&mut self, viewport: (f32, f32)) {
        if self.viewport != viewport {
            self.viewport = viewport;
            let prefs = MediaPrefs { height: Some(viewport.1), ..self.page.prefs };
            self.page.set_prefs(prefs);
        }
    }

    /// E99-M5: the space the frame's document is painted in — its page
    /// space mapped into the parent's: the content box's offset and clip,
    /// the frame's scroll offset, the box's own space (transforms, the
    /// ancestors' scroll offsets and clips). `None`: not painted.
    fn space(&self) -> Option<Space> {
        let (content, sp) = self.place?;
        let clip = Some(sp.rect(content).unwrap_or_default());
        let (x, y) = (content.x - self.scroll.0, content.y - self.scroll.1);
        Some(Space { clip, ..sp }.moved(x, y))
    }

    /// The pixel rows of the document the box shows.
    fn rows(&self) -> std::ops::Range<u32> {
        let top = self.scroll.1.max(0.0) as u32;
        top..top + self.viewport.1.round() as u32
    }
}

/// The part of a child's render its box shows, as an image the size of the
/// box (the document is at least that large, but for what no pixmap can be).
fn crop(
    pixmap: &Pixmap,
    scroll: (f32, f32),
    viewport: (f32, f32),
) -> DecodedImage {
    let (width, height) = ((viewport.0.round() as u32).min(pixmap.width()), (viewport.1.round() as u32).min(pixmap.height()));
    let x = (scroll.0.max(0.0) as u32).min(pixmap.width());
    let y = (scroll.1.max(0.0) as u32).min(pixmap.height());
    let (w, h) = (
        width.min(pixmap.width() - x),
        height.min(pixmap.height() - y),
    );
    let mut rgba = vec![0; (width * height * 4) as usize];
    for row in 0..h {
        let from = ((y + row) * pixmap.width() + x) as usize;
        let to = &mut rgba[(row * width * 4) as usize..][..w as usize * 4];
        for (p, out) in pixmap.pixels()[from..from + w as usize]
            .iter()
            .zip(to.chunks_exact_mut(4))
        {
            let c = p.demultiply();
            out.copy_from_slice(&[c.red(), c.green(), c.blue(), c.alpha()]);
        }
    }
    DecodedImage::new(width, height, rgba)
}

/// The serialized origin of a frame document at `url` nested in the
/// documents at `chain`: an `about:` document has its creator's.
fn origin(url: &Url, chain: &[Url]) -> String {
    let own = [url.clone()];
    let mut urls = own.iter().chain(chain.iter().rev());
    let url = urls.find(|u| u.scheme() != "about");
    url.map_or_else(|| "null".into(), |u| u.origin().ascii_serialization())
}

/// A child page from the document the script side holds for the frame: its
/// scripts ran there, nothing runs again.
fn from_snapshot<'a>(page: &Page<'a>, snap: &starfish_js::FrameSnapshot) -> Page<'a> {
    let about = snap.url.scheme() == "about";
    let base = crate::document_base(&snap.doc, if about { &page.base } else { &snap.url });
    let chain = (&page.chain[..], snap.url.clone());
    let (doc, frames) = (snap.doc.clone(), snap.frames.clone());
    let loader = page.loader.clone();
    let prefs = MediaPrefs { height: None, ..page.prefs }; // `ChildFrame::new` sets it
    let fonts = snap.fonts.clone().and_then(|f| f.into_any()?.downcast().ok()); // E152-M3
    Page {
        // E99-M5: default actions write to the frame's realm document.
        remote: snap.live.clone(),
        framed_as: snap.asker.clone(), // E143-M9
        seen: doc.mutation_version(),
        ..Page::from_document(doc.clone(), doc, fonts, chain, base, frames, loader, prefs)
    }
}

/// Load the document of an iframe with these `srcdoc` / `src` attributes
/// (HTML "process the iframe attributes") for a box `width` wide; an empty
/// document when it has none, may not be loaded or fails to load. Returns
/// it with its origin.
// shortcut: `loading=lazy` (loads at once), `referrerpolicy` and `allow`
// are ignored; `javascript:` URLs give an empty document; a `#fragment`
// does not scroll the frame; do them when a page or list needs it.
fn load<'a>(
    page: &Page<'a>,
    element: NodeId,
    srcdoc: Option<&str>,
    src: Option<&str>,
    width: f32,
) -> (Page<'a>, String) {
    if let Some(html) = srcdoc.filter(|_| page.chain.len() <= MAX_DEPTH) {
        let url = Url::parse("about:srcdoc").expect("static URL");
        let child = open(page, element, html, ("UTF-8", &[]), &url, width);
        return sandboxed(child, origin(&url, &page.chain));
    }
    let url = src
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .and_then(|s| page.base.join(s).ok());
    let blank = Url::parse("about:blank").expect("static URL");
    load_url(page, element, url.unwrap_or(blank), None, width)
}

/// Parse `html` as the document of the frame of `element` at `url`, with
/// the response's (encoding, headers), and run its scripts.
fn open<'a>(
    page: &Page<'a>,
    element: NodeId,
    html: &str,
    (encoding, headers): (&'static str, &[(String, String)]),
    url: &Url,
    width: f32,
) -> Page<'a> {
    // E99-M5: the element's `sandbox` (and the page's own) is a policy of
    // the frame document, filed like a response header: `Csp::sandboxed`
    // then blocks its scripts, and the script side makes its origin opaque.
    let sandbox = sandbox_policies(page.doc.csp(), page.doc.get_attribute(element, "sandbox"));
    let policy = |p: String| ("content-security-policy".to_string(), p);
    let headers: Vec<_> = headers
        .iter()
        .cloned()
        .chain(sandbox.into_iter().map(policy))
        .collect();
    // An `about:` document resolves URLs against its parent's base.
    let about = (url.scheme() == "about").then_some(&page.base);
    let (loader, live) = (page.loader.clone(), page.live.clone());
    let frame = (&page.chain[..], about, Some((&page.doc, element)));
    let doc = (encoding, &headers[..]);
    let prefs = MediaPrefs { height: None, ..page.prefs }; // `ChildFrame::new` sets it
    Page::load_with(html, doc, url, width, loader, live, prefs, frame)
}

/// E99-M5: a frame document's origin is opaque when its sandbox lacks
/// `allow-same-origin`.
fn sandboxed<'a>(child: Page<'a>, origin: String) -> (Page<'a>, String) {
    let opaque = Csp::of(child.doc.csp()).sandboxed("allow-same-origin");
    let origin = if opaque { "null".into() } else { origin };
    (child, origin)
}

/// Load `url` (E99-M5: a form submission's with its `post` body) as the
/// document of the frame of `element`; `about:` and `javascript:` URLs
/// give an empty `about:blank` document.
fn load_url<'a>(
    page: &Page<'a>,
    element: NodeId,
    url: Url,
    post: Option<&(String, Vec<u8>)>,
    width: f32,
) -> (Page<'a>, String) {
    let open = |html: &str, doc: (&'static str, &[(String, String)]), url: &Url| {
        open(page, element, html, doc, url, width)
    };
    let blank = Url::parse("about:blank").expect("static URL");
    let empty = || (open("", ("UTF-8", &[]), &blank), "null".to_string());
    if page.chain.len() > MAX_DEPTH {
        return empty();
    }
    if matches!(url.scheme(), "about" | "javascript") {
        let child = open("", ("UTF-8", &[]), &blank);
        return sandboxed(child, origin(&blank, &page.chain));
    }
    // A document does not nest itself: a frame whose URL (fragment aside) is
    // an ancestor's stays empty.
    let bare = |u: &Url| {
        let mut u = u.clone();
        u.set_fragment(None);
        u
    };
    if page.chain.iter().any(|a| bare(a) == bare(&url)) {
        return empty();
    }
    let loader = crate::guarded(&page.doc, &page.base, &*page.loader, "frame-src");
    let res = match post {
        Some((content_type, body)) => loader.post(&url, content_type, body),
        None => loader.document(&url, &|_| true),
    };
    let Ok(res) = res else {
        return empty();
    };
    let url = res.final_url.clone().unwrap_or(url);
    if !may_embed(&res, &url, &page.chain) {
        return empty();
    }
    let content_type = res.content_type.as_deref();
    let image = content_type.is_some_and(|t| t.trim_start().starts_with("image/"));
    let child = if image {
        // An image document: the image alone (a URL has no `"`).
        let html = format!("<body style=\"margin:0\"><img src=\"{url}\">");
        open(&html, ("UTF-8", &[]), &url)
    } else {
        let (html, encoding) = starfish_net::decode_html(&res.bytes, content_type);
        open(&html, (encoding, &res.headers), &url)
    };
    sandboxed(child, origin(&url, &page.chain))
}

// --- E99-M5: input ---

/// Handles are `NodeId`s from here up: no document has that many nodes.
const HANDLE: u32 = 1 << 31;

/// The names a page gives the nodes of its child frames' documents: a
/// handle stands for (the `<iframe>` element, the node as that frame's page
/// names it — a handle again for a node of a nested frame).
// shortcut: handles are never dropped (a table entry per frame node the
// pointer could reach, for the page's lifetime), and one kept across the
// frame's navigation names whatever node has that index in the new
// document; give them a generation when a long-lived page shows either.
#[derive(Default)]
pub(crate) struct Handles {
    nodes: Vec<(NodeId, NodeId)>,
    ids: HashMap<(NodeId, NodeId), NodeId>,
}

impl Handles {
    pub(crate) fn id(&mut self, frame: NodeId, node: NodeId) -> NodeId {
        let next = NodeId::from_index(HANDLE + self.nodes.len() as u32);
        *self.ids.entry((frame, node)).or_insert_with(|| {
            self.nodes.push((frame, node));
            next
        })
    }
}

/// What the handle `node` stands for; `None` for a node of `page`'s own
/// document.
pub(crate) fn node_of(page: &Page<'_>, node: NodeId) -> Option<(NodeId, NodeId)> {
    let index = node.index().checked_sub(HANDLE)?;
    page.handles.borrow().nodes.get(index as usize).copied()
}

/// Whether `page` can still be asked about `node`: a node of its document,
/// or a handle it gave out.
fn knows(page: &Page<'_>, node: NodeId) -> bool {
    match node.index() < HANDLE {
        true => node.index() < page.doc.node_count(),
        false => node_of(page, node).is_some(),
    }
}

/// Run `f` on the page of the frame the handle `node` is in, with the node
/// as that page names it. `None`: `node` is the page's own (the caller goes
/// on); the default when the frame or the node is gone.
pub(crate) fn with<'a, R: Default>(
    page: &mut Page<'a>,
    node: NodeId,
    f: impl FnOnce(&mut Page<'a>, NodeId) -> R,
) -> Option<R> {
    let (frame, inner) = node_of(page, node)?;
    let out = match page.children.get_mut().get_mut(&frame) {
        Some(child) if knows(&child.page, inner) => f(&mut child.page, inner),
        _ => R::default(),
    };
    // What `f` wrote to a frame document of the page's script context is
    // seen (`ScriptSession::frames`), not a change the scripts made.
    if page.session.is_some() {
        resync(page);
    }
    Some(out)
}

/// [`with`] for a question: nothing changes.
pub(crate) fn peek<R: Default>(
    page: &Page<'_>,
    node: NodeId,
    f: impl FnOnce(&Page<'_>, NodeId) -> R,
) -> Option<R> {
    let (frame, inner) = node_of(page, node)?;
    let children = page.children.borrow();
    Some(match children.get(&frame) {
        Some(child) if knows(&child.page, inner) => f(&child.page, inner),
        _ => R::default(),
    })
}

/// [`peek`] for a question answered with a node of the frame's document:
/// the answer as `page` names it.
pub(crate) fn peek_node(
    page: &Page<'_>,
    node: NodeId,
    f: impl FnOnce(&Page<'_>, NodeId) -> Option<NodeId>,
) -> Option<Option<NodeId>> {
    let (frame, _) = node_of(page, node)?;
    let found = peek(page, node, f).flatten();
    Some(found.map(|n| page.handles.borrow_mut().id(frame, n)))
}

/// The hit walk met the box of the `<iframe>` `frame` (content box
/// `content`, painted in `sp`): add its document's hit boxes and scrollers,
/// in the page's space and under the page's names, where the frame is in
/// the paint order. The frame itself scrolls under the element's own id.
pub(crate) fn hits(
    page: &Page<'_>,
    frame: NodeId,
    (content, sp): (Rect, Space),
    hit: &mut Vec<(Rect, NodeId)>,
    svgs: &mut Vec<(usize, Rect, NodeId)>,
    scrollers: &mut Vec<(Rect, NodeId)>,
) {
    let mut children = page.children.borrow_mut();
    let Some(child) = children.get_mut(&frame) else {
        return;
    };
    child.place = Some((content, sp));
    let Some(inner) = child.space() else {
        return;
    };
    if child.height > child.viewport.1 {
        scrollers.extend(sp.rect(content).map(|r| (r, frame)));
    }
    let mut handles = page.handles.borrow_mut();
    for &(before, r, n) in &child.info.svgs {
        let kept = child.info.hit[..before].iter().filter(|h| inner.rect(h.0).is_some()).count();
        let id = handles.id(frame, n);
        svgs.extend(inner.rect(r).map(|r| (hit.len() + kept, r, id)));
    }
    let mut named = |list: &[(Rect, NodeId)], out: &mut Vec<(Rect, NodeId)>| {
        let placed = list.iter().filter_map(|&(r, n)| Some((inner.rect(r)?, n)));
        out.extend(placed.map(|(r, n)| (r, handles.id(frame, n))));
    };
    named(&child.info.hit, hit);
    named(&child.info.scrollers, scrollers);
}

/// E156-M3: the point `at` of `page` on the page of the frame `node` is in.
pub(crate) fn page_point(page: &Page<'_>, node: NodeId, at: (f32, f32)) -> (f32, f32) {
    let frame = node_of(page, node).map(|n| n.0);
    let children = page.children.borrow();
    let space = frame.and_then(|f| children.get(&f)?.space());
    space.and_then(|s| s.back(at)).unwrap_or(at)
}

/// After the hit walk: the frames' links, and the caret of the frame that
/// has the focus (`focus`: the page's focused element), in `info`.
pub(crate) fn merge(page: &Page<'_>, focus: Option<NodeId>, info: &mut PageInfo) {
    for (id, child) in page.children.borrow().iter() {
        let Some(sp) = child.space() else {
            continue;
        };
        // E143-M9: with the documents they are in.
        let (links, askers, mut run) = (&child.info.links, &child.info.askers, None);
        for (i, (r, u)) in links.iter().enumerate() {
            let Some(r) = sp.rect(*r) else { continue };
            let now = askers.iter().rposition(|(from, _)| *from <= i);
            if run != Some(now) {
                let asker = now.and_then(|k| askers[k].1.clone());
                info.askers.push((info.links.len(), asker));
                run = Some(now);
            }
            info.links.push((r, u.clone()));
        }
        if focus == Some(*id) {
            info.caret = child.info.caret.and_then(|r| sp.rect(r));
        }
    }
}

/// A viewport point of `page` (`client`, the page scrolled by `scroll_y`)
/// as the frame the handle `node` is in sees it: (its viewport point, its
/// own scroll offset). Unchanged for a node of the page's own.
pub(crate) fn local(
    page: &Page<'_>,
    node: NodeId,
    client: (f32, f32),
    scroll_y: f32,
) -> ((f32, f32), f32) {
    let children = page.children.borrow();
    let child = node_of(page, node).and_then(|(frame, _)| children.get(&frame));
    let Some((child, (content, sp))) = child.and_then(|c| Some((c, c.place?))) else {
        return (client, scroll_y);
    };
    // Page space → the layout space of the content box.
    let page = (client.0, client.1 + scroll_y);
    let (x, y) = sp.back(page).unwrap_or(page);
    ((x - content.x, y - content.y), child.scroll.1)
}

/// Where an event at the handle `node` is dispatched by `page`'s script
/// context: (the `<iframe>` elements down to the frame, the node in its
/// document, `at` — a viewport point and scroll offset — as that frame
/// sees it). `None`: `node` is the page's own, the page has no context, or
/// the frame is gone.
#[allow(clippy::type_complexity)]
pub(crate) fn realm(
    page: &Page<'_>,
    node: NodeId,
    at: ((f32, f32), f32),
) -> Option<(Vec<NodeId>, NodeId, ((f32, f32), f32))> {
    fn descend(
        page: &Page<'_>,
        node: NodeId,
        at: ((f32, f32), f32),
        path: &mut Vec<NodeId>,
    ) -> Option<(NodeId, ((f32, f32), f32))> {
        let Some((frame, inner)) = node_of(page, node) else {
            return Some((node, at));
        };
        let at = local(page, node, at.0, at.1);
        path.push(frame);
        let children = page.children.borrow();
        // A frame the render loaded has a context of its own.
        let child = children.get(&frame)?;
        let owned = matches!(child.source, Source::Snapshot(..));
        descend(&child.page, inner, at, path).filter(|_| owned)
    }
    page.session.as_ref()?;
    node_of(page, node)?;
    let mut path = Vec::new();
    let (node, at) = descend(page, node, at, &mut path)?;
    Some((path, node, at))
}

/// `Page::set_interaction`: the page's own part of `i` (a handle is its
/// `<iframe>` element — the frame is what the page sees hovered, pressed
/// and focused) after giving each frame its part. Also returns whether a
/// frame can look different for it.
// shortcut: only the pointer takes the focus into a frame — Tab walks the
// page's own document (`Page::next_focusable`) and skips frames, and the
// `<iframe>` element gets no `focus` / `blur` event of its own; walk the
// frames' focusables in tree order when keyboard users need framed forms.
pub(crate) fn interact(page: &mut Page<'_>, i: Interaction) -> (Interaction, bool) {
    if page.children.get_mut().is_empty() {
        return (i, false);
    }
    let parts = [i.hover, i.active, i.focus].map(|n| n.and_then(|n| node_of(page, n)));
    let own = |n: Option<NodeId>, part: Option<(NodeId, NodeId)>| part.map_or(n, |p| Some(p.0));
    let (mut dynamic, mut wrote) = (false, false);
    for (id, child) in page.children.get_mut().iter_mut() {
        let inner = |part: Option<(NodeId, NodeId)>| {
            let part = part.filter(|(frame, n)| frame == id && knows(&child.page, *n));
            part.map(|(_, n)| n)
        };
        let given = Interaction {
            hover: inner(parts[0]),
            active: inner(parts[1]),
            focus: inner(parts[2]),
            target: child.page.doc.interaction().target, // E232-M1: its own
            by_pointer: i.by_pointer,
        };
        if given != child.given {
            child.given = given;
            dynamic |= child.page.set_interaction(given);
            wrote = true;
        }
    }
    if wrote && page.session.is_some() {
        resync(page); // as in `with`
    }
    let own = Interaction {
        hover: own(i.hover, parts[0]),
        active: own(i.active, parts[1]),
        focus: own(i.focus, parts[2]),
        target: i.target,
        by_pointer: i.by_pointer,
    };
    (own, dynamic)
}

/// The wheel over the frame of the `<iframe>` `frame`: scroll its document
/// by `dy`, clamped to its range. `None`: no such frame; else whether it
/// moved.
// shortcut: vertical only, and the frame's scripts are not told (no
// `scroll` event, `scrollY` stays 0); dispatch one when a framed page
// listens for it.
pub(crate) fn scroll(page: &mut Page<'_>, frame: NodeId, dy: f32) -> Option<bool> {
    let child = page.children.get_mut().get_mut(&frame)?;
    let max = (child.height - child.viewport.1).max(0.0);
    let to = (child.scroll.1.min(max) + dy).clamp(0.0, max);
    let moved = to != child.scroll.1;
    child.scroll.1 = to;
    child.page.scroll_to(to); // E108-M8
    Some(moved)
}

/// What a followed link or submitted form navigates.
pub(crate) enum Nav {
    /// The document the node is in.
    Own,
    /// The document that one is framed in (`target=_parent`).
    Parent,
    /// The window (`target=_top`).
    Top,
    /// A frame the script context of an embedding page owns, by its chain
    /// of `<iframe>` elements below that page.
    Realm(Vec<NodeId>),
    /// Nothing more: a frame was navigated, or nothing may be.
    Done,
}

/// The browsing context a navigation started at `node` (a link, a submit
/// control) targets (HTML §7.3.1.7, the valid keywords).
// shortcut: a frame name as the target, `<base target>` and `rel` are not
// looked at (the document itself navigates), and `_blank` goes nowhere;
// resolve names when a page links between its frames.
fn target(doc: &Document, node: NodeId) -> Nav {
    let mut up = std::iter::successors(Some(node), |&n| doc.parent(n));
    let name = up.find_map(|n| match doc.tag_name(n) {
        Some("a" | "area" | "form") => doc.get_attribute(n, "target"),
        Some("button" | "input") => doc.get_attribute(n, "formtarget"),
        _ => None,
    });
    match name.map(str::to_ascii_lowercase).as_deref() {
        Some("_top") => Nav::Top,
        Some("_parent") => Nav::Parent,
        Some("_blank") => Nav::Done,
        _ => Nav::Own,
    }
}

/// E143-M9: may the document of `asker`, in which the user followed a link or
/// submitted a form at `node`, navigate what its `target` names (the rules of
/// the script side's `may_navigate`)?
pub(crate) fn may_navigate(page: &Page<'_>, node: NodeId, asker: Option<&Asker>) -> bool {
    /// The origins of the documents down to the one with `node`, that one's
    /// policies, and what `node` targets.
    fn walk(page: &Page<'_>, node: NodeId, up: &mut Vec<String>) -> Option<(Csp, Nav)> {
        let Some((frame, inner)) = node_of(page, node) else {
            return Some((Csp::of(page.doc.csp()), target(&page.doc, node)));
        };
        let children = page.children.borrow();
        let child = children.get(&frame).filter(|c| knows(&c.page, inner))?;
        up.push(child.page.asker().map_or_else(|| child.origin.clone(), |a| a.origin));
        walk(&child.page, inner, up)
    }
    let mut up = vec![page.asker().map_or_else(|| origin(&page.base, &[]), |a| a.origin)];
    let Some((csp, nav)) = walk(page, node, &mut up) else {
        return false;
    };
    let (own, csp) = match asker {
        Some(a) => (a.origin.clone(), Csp::of(a.csp.as_ref())),
        None => (up.last().cloned().unwrap_or_default(), csp),
    };
    let to = match nav {
        Nav::Top => 0,
        Nav::Parent => up.len().saturating_sub(2),
        _ => return true,
    };
    match to {
        0 => !csp.sandboxed("allow-top-navigation"),
        to => !csp.sandboxed("") && own != "null" && up[..=to].contains(&own),
    }
}

/// The user followed a link / submitted a form (`to`) at `node`: navigate
/// the frame it is in, and say what is left for the caller — `Own`: `page`
/// itself navigates (always so for a node of its own document, bar its
/// `target`), `Top`: the window does.
pub(crate) fn navigate(page: &mut Page<'_>, node: NodeId, to: &Submission) -> Nav {
    let Some((frame, inner)) = node_of(page, node) else {
        return target(&page.doc, node);
    };
    let Some(child) = page.children.get_mut().get_mut(&frame) else {
        return Nav::Done;
    };
    if !knows(&child.page, inner) {
        return Nav::Done;
    }
    let snapshot = matches!(child.source, Source::Snapshot(..));
    let stay = Csp::of(child.page.doc.csp()).sandboxed("allow-top-navigation");
    let path = match navigate(&mut child.page, inner, to) {
        // E143-M6: a frame with a script context of its own runs it there.
        Nav::Own if to.url.scheme() == "javascript" && !snapshot => {
            child.page.run_url(&to.url, to.asker.as_ref());
            return Nav::Done;
        }
        Nav::Own if snapshot => vec![frame],
        Nav::Own => {
            reload(page, frame, to);
            return Nav::Done;
        }
        Nav::Realm(mut path) => {
            path.insert(0, frame);
            path
        }
        Nav::Parent => return Nav::Own,
        Nav::Top if stay => return Nav::Done,
        other => return other,
    };
    // A frame of a script context: the page that has the context loads it.
    if page.session.is_none() {
        return Nav::Realm(path);
    }
    let (url, post) = (&to.url, to.post.clone());
    page.dispatch(|s| s.navigate_frame(&path, url, post, to.asker.as_ref()));
    Nav::Done
}

/// Navigate the frame of `frame` — one the render loaded — to `to`.
fn reload(page: &mut Page<'_>, frame: NodeId, to: &Submission) {
    let Some(width) = page.children.get_mut().get(&frame).map(|c| c.viewport.0) else {
        return;
    };
    let (child, origin) = load_url(page, frame, to.url.clone(), to.post.as_ref(), width);
    if let Some(old) = page.children.get_mut().get_mut(&frame) {
        let (viewport, source) = (
            old.viewport,
            std::mem::replace(&mut old.source, Source::Attrs(None, None)),
        );
        *old = ChildFrame::new(child, viewport, origin, source);
    }
    *page.frame.get_mut() = None; // the page paints the new document
}

/// What the scripts of the frames the render loaded asked their embedder
/// for (`location.href = …`, `location.reload()` in a frame): the frame
/// navigates. Returns whether one did.
// shortcut: the rest is dropped (`focus()`, `history` — a frame has no
// session history), and a reload goes back to the element's `src`; pass
// them on when a framed page needs one.
fn requests(page: &mut Page<'_>) -> bool {
    let mut any = false;
    let ids: Vec<NodeId> = page.children.get_mut().keys().copied().collect();
    for id in ids {
        let Some(child) = page.children.get_mut().get_mut(&id) else {
            continue;
        };
        let to = child
            .page
            .take_requests()
            .into_iter()
            .find_map(|r| match r {
                crate::HostRequest::Navigate(url, asker, _) => Some(Some((url, asker))),
                crate::HostRequest::Reload => Some(None),
                _ => None,
            });
        match to {
            Some(Some((url, asker))) if url.scheme() == "javascript" => {
                child.page.run_url(&url, asker.as_ref()); // E143-M9
            }
            Some(Some((url, asker))) => {
                reload(page, id, &Submission { url, post: None, asker })
            }
            Some(None) => {
                // From the attributes again, at the next render.
                page.children.get_mut().remove(&id);
                *page.frame.get_mut() = None;
            }
            None => continue,
        }
        any = true;
    }
    any
}

/// May the response `res` (from `url`) be shown in a frame nested in the
/// documents at `chain`? CSP `frame-ancestors` (CSP3 §6.4.2), else
/// `X-Frame-Options` (HTML §7.4.6.3).
fn may_embed(res: &Resource, url: &Url, chain: &[Url]) -> bool {
    // An `about:` ancestor has its creator's origin, and that one is in the
    // chain too.
    let ancestors = || chain.iter().filter(|u| u.scheme() != "about");
    let names = |policy: &str| {
        let directives = policy.split(';');
        let mut names = directives.filter_map(|d| d.split_ascii_whitespace().next());
        names.any(|n| n.eq_ignore_ascii_case("frame-ancestors"))
    };
    // Only the policies with the directive: it has no `default-src` fallback.
    let policies: Vec<String> = res
        .header_values("content-security-policy")
        .filter(|p| names(p))
        .map(str::to_string)
        .collect();
    if !policies.is_empty() {
        let csp = Csp::new(url.as_str(), &policies);
        return ancestors().all(|a| csp.allows_url("frame-ancestors", a, None));
    }
    let mut options: Vec<String> = res
        .header_values("x-frame-options")
        .map(str::to_ascii_lowercase)
        .collect();
    options.sort();
    options.dedup();
    match &options[..] {
        [] => true,
        [one] => match one.as_str() {
            "deny" => false,
            "sameorigin" => ancestors().all(|a| a.origin() == url.origin()),
            _ => true,
        },
        // Conflicting values refuse; several unknown ones are ignored.
        many => !many
            .iter()
            .any(|v| matches!(v.as_str(), "deny" | "allowall" | "sameorigin")),
    }
}

#[cfg(test)]
mod e99_tests {
    use super::*;
    use starfish_net::{LoadError, ResourceLoader};
    use starfish_style::MediaPrefs;

    #[test]
    fn iframe_boxes_are_content_boxes() {
        let html = "<body style='margin:0'><iframe width=200 height=100 \
                    style='border:2px solid;padding:3px;display:block'></iframe>\
                    <embed width=10 height=10>";
        let doc = starfish_html::parse(html);
        let styled = starfish_style::style_tree(&doc, &[]);
        let root = starfish_layout::layout_default(&doc, &styled, 800.0);
        let mut boxes = Vec::new();
        iframe_boxes(&root, &doc, &mut boxes);
        assert_eq!(boxes.len(), 1);
        let r = boxes[0].1;
        assert_eq!((r.x, r.y, r.width, r.height), (5.0, 5.0, 200.0, 100.0));
    }

    /// Serves `(path, response headers, body)` under `http://a.test/` (and
    /// any other host); counts the fetches.
    struct Site(
        Vec<(&'static str, &'static str, &'static str)>,
        std::cell::Cell<usize>,
    );

    impl ResourceLoader for Site {
        fn fetch(&self, url: &Url) -> Result<Resource, LoadError> {
            self.1.set(self.1.get() + 1);
            let found = self.0.iter().find(|(path, ..)| *path == url.path());
            let (_, headers, body) = found.ok_or_else(|| LoadError::NotFound(url.clone()))?;
            let headers = headers.lines().filter_map(|l| l.split_once(": "));
            Ok(Resource {
                bytes: body.as_bytes().to_vec(),
                content_type: Some("text/html".into()),
                final_url: None,
                headers: headers
                    .map(|(n, v)| (n.to_string(), v.to_string()))
                    .collect(),
            })
        }
    }

    const GREEN: &str = "<body style='margin:0;background:#008000'>";
    const FRAME: &str = "display:block;border:0;width:100px;height:50px";

    fn site(files: &[(&'static str, &'static str, &'static str)]) -> Site {
        Site(files.to_vec(), Default::default())
    }

    fn top<'s>(body: &str, site: &'s Site) -> Page<'s> {
        let html = format!("<body style='margin:0'>{body}");
        let url = Url::parse("http://a.test/top.html").unwrap();
        Page::load(&html, &url, 200.0, site, MediaPrefs::default())
    }

    fn px(pm: &Pixmap, x: u32, y: u32) -> (u8, u8, u8) {
        let p = pm.pixel(x, y).unwrap();
        (p.red(), p.green(), p.blue())
    }

    const G: (u8, u8, u8) = (0, 128, 0);
    const W: (u8, u8, u8) = (255, 255, 255);

    /// E108: `location` of another window resolves against the caller, a script
    /// inserted before its `src` runs, and a frame's scripts see the size of its
    /// box and its linked sheets.
    #[cfg(feature = "js")]
    #[test]
    fn frame_scripts_see_their_window_and_sheets() {
        let child = "<link rel=stylesheet href=/s.css><div class=a id=a></div><script>\
                     var s=document.createElement('script');document.head.append(s);\
                     s.src='/late.js'</script>";
        let late = "if (a.offsetWidth === 70 && innerWidth === 100 && innerHeight === 50) \
                    document.body.style.background = '#008000'";
        let site = site(&[
            ("/child.html", "", child),
            ("/s.css", "", ".a{width:70px}"),
            ("/late.js", "", late),
        ]);
        let mut page = top(
            &format!(
                "<iframe id=f style='{FRAME}'></iframe>\
                 <script>f.contentWindow.location.replace('child.html')</script>"
            ),
            &site,
        );
        for i in 1..6 {
            page.advance(i as f32 * 0.05);
        }
        assert_eq!(px(&page.render(200.0, 0.0).0, 50, 25), G);
    }

    #[test]
    fn src_frame_is_loaded_and_painted_in_the_content_box() {
        let site = site(&[("/child.html", "", GREEN)]);
        let style = "display:block;margin:10px;border:4px solid #0000ff;padding:6px;\
                     width:100px;height:50px";
        let page = top(
            &format!("<iframe src='child.html' style='{style}'></iframe>"),
            &site,
        );
        let (pm, info) = page.render(200.0, 0.0);
        // Border 10..14, padding 14..20, the child from (20, 20) to (120, 70).
        assert_eq!(px(&pm, 12, 30), (0, 0, 255));
        assert_eq!(px(&pm, 17, 30), W);
        assert_eq!(px(&pm, 20, 20), G);
        assert_eq!(px(&pm, 119, 69), G);
        assert_eq!(px(&pm, 121, 30), W);
        assert_eq!(px(&pm, 60, 71), W);
        assert!(!info.animated);
        // No placeholder: no grey outline, no URL label.
        let list = page.list.borrow();
        let cmds = &list.as_ref().unwrap().0;
        assert!(!cmds
            .iter()
            .any(|c| matches!(c, crate::PaintCmd::GlyphRun { .. })));
        // A second render neither fetches nor loads again.
        let fetches = site.1.get();
        drop(list);
        assert_eq!(page.render(200.0, 0.0).0.data(), pm.data());
        assert_eq!(site.1.get(), fetches);
        let children = page.children.borrow();
        let child = children.values().next().unwrap();
        assert_eq!(child.viewport, (100.0, 50.0));
        assert_eq!(child.origin, "http://a.test");
        assert_eq!(child.page.full_renders.get(), 1);
    }

    #[test]
    fn srcdoc_wins_and_blank_frames_are_transparent() {
        let site = site(&[("/child.html", "", "<body style='background:#ff0000'>")]);
        let body = format!(
            "<div style='background:#0000ff'>\
             <iframe src='child.html' srcdoc=\"{GREEN}\" style='{FRAME}'></iframe>\
             <iframe style='{FRAME}'></iframe>\
             <iframe src='about:blank' style='{FRAME}'></iframe>\
             <iframe srcdoc='<p>text' style='{FRAME}'></iframe></div>"
        );
        let page = top(&body, &site);
        let (pm, _) = page.render(200.0, 0.0);
        assert_eq!(px(&pm, 50, 25), G);
        assert_eq!(site.1.get(), 0, "srcdoc: `src` is not fetched");
        // A frame's canvas is transparent: the parent's blue shows through.
        assert_eq!(px(&pm, 50, 75), (0, 0, 255));
        assert_eq!(px(&pm, 50, 125), (0, 0, 255));
        assert_eq!(px(&pm, 99, 199), (0, 0, 255));
        let children = page.children.borrow();
        assert!(children.values().all(|c| c.origin == "http://a.test"));
    }

    #[test]
    fn srcdoc_resolves_against_the_parent_base() {
        let site = site(&[("/dir/inner.html", "", GREEN)]);
        let body = format!(
            "<base href='http://a.test/dir/'>\
             <iframe srcdoc=\"<body style='margin:0'><iframe src='inner.html' style='{FRAME}'>\
             </iframe>\" style='{FRAME}'></iframe>"
        );
        let (pm, _) = top(&body, &site).render(200.0, 0.0);
        assert_eq!(px(&pm, 50, 25), G);
    }

    #[test]
    fn nested_frames_paint_and_recursion_stops() {
        let inner = "<body style='margin:0'><div style='height:10px'></div>\
                     <iframe src='leaf.html' style='display:block;border:0;width:40px;height:20px'>\
                     </iframe>";
        // `self.html` embeds itself: the inner copy stays empty.
        let itself = "<body style='margin:0;background:#008000'>\
                      <iframe src='self.html#again' style='display:block;border:0;margin:10px;\
                      width:50px;height:20px;background:#ffffff'></iframe>";
        let site = site(&[
            ("/mid.html", "", inner),
            ("/leaf.html", "", GREEN),
            ("/self.html", "", itself),
        ]);
        let body = format!(
            "<iframe src='mid.html' style='{FRAME}'></iframe>\
             <iframe src='self.html' style='{FRAME}'></iframe>"
        );
        let page = top(&body, &site);
        let (pm, _) = page.render(200.0, 0.0);
        assert_eq!(px(&pm, 20, 5), W);
        assert_eq!(px(&pm, 20, 20), G);
        assert_eq!(px(&pm, 45, 20), W);
        assert_eq!(px(&pm, 5, 55), G); // self.html
        assert_eq!(px(&pm, 30, 70), W); // its own frame: white box, no green inside
        assert_eq!(site.1.get(), 3, "self.html is fetched once");
    }

    #[test]
    fn deep_nesting_stops_at_the_limit() {
        // Each level is a new URL (`?n`), so only the depth limit stops it.
        struct Deep(std::cell::Cell<usize>);
        impl ResourceLoader for Deep {
            fn fetch(&self, _: &Url) -> Result<Resource, LoadError> {
                self.0.set(self.0.get() + 1);
                let n = self.0.get();
                let html = format!("<iframe src='deep.html?{n}' width=50 height=50></iframe>");
                Ok(Resource {
                    bytes: html.into_bytes(),
                    content_type: None,
                    final_url: None,
                    headers: Vec::new(),
                })
            }
        }
        let deep = Deep(Default::default());
        let url = Url::parse("http://a.test/top.html").unwrap();
        let html = "<iframe src='deep.html' width=50 height=50></iframe>";
        Page::load(html, &url, 200.0, &deep, MediaPrefs::default()).render(200.0, 0.0);
        assert_eq!(deep.0.get(), MAX_DEPTH);
    }

    #[test]
    fn refused_and_failed_frames_are_empty() {
        let none = "Content-Security-Policy: default-src *; frame-ancestors 'none'";
        let site = site(&[
            ("/deny.html", "X-Frame-Options: DENY", GREEN),
            ("/same.html", "x-frame-options: SameOrigin", GREEN),
            ("/both.html", "X-Frame-Options: sameorigin, allowall", GREEN),
            ("/none.html", none, GREEN),
            (
                "/self.html",
                "Content-Security-Policy: frame-ancestors 'self'",
                GREEN,
            ),
            // `frame-ancestors` is checked instead of X-Frame-Options, and
            // `default-src` says nothing about ancestors.
            (
                "/csp.html",
                "Content-Security-Policy: frame-ancestors *\nX-Frame-Options: deny",
                GREEN,
            ),
            (
                "/other.html",
                "Content-Security-Policy: default-src 'unsafe-inline'",
                GREEN,
            ),
        ]);
        let frames = [
            ("deny.html", W),
            ("same.html", G),
            ("http://b.test/same.html", W),
            ("both.html", W),
            ("none.html", W),
            ("self.html", G),
            ("http://b.test/self.html", W),
            ("csp.html", G),
            ("other.html", G),
            ("missing.html", W),
        ];
        let iframe =
            |(src, _): &(&str, _)| format!("<iframe src='{src}' style='{FRAME}'></iframe>");
        let page = top(&frames.iter().map(iframe).collect::<String>(), &site);
        let (pm, _) = page.render(200.0, 0.0);
        for (i, (src, want)) in frames.iter().enumerate() {
            assert_eq!(px(&pm, 50, i as u32 * 50 + 25), *want, "{src}");
        }
    }

    #[test]
    fn child_larger_than_its_box_is_clipped_and_scrolls() {
        let tall = "<body style='margin:0'>\
                    <div style='width:300px;height:100px;background:#008000'></div>\
                    <div style='width:300px;height:100px;background:#0000ff'></div>";
        let site = site(&[("/tall.html", "", tall)]);
        let body = format!(
            "<iframe src='tall.html' style='{FRAME};margin:10px;border-radius:25px'></iframe>"
        );
        let page = top(&body, &site);
        let (pm, _) = page.render(200.0, 0.0);
        assert_eq!(px(&pm, 60, 35), G);
        assert_eq!(px(&pm, 109, 35), G);
        // Nothing right of or below the 100×50 box at (10, 10) …
        assert_eq!(px(&pm, 111, 35), W);
        assert_eq!(px(&pm, 60, 61), W);
        assert_eq!(pm.height(), 70);
        // … and the corner radius cuts the child too.
        assert_eq!(px(&pm, 12, 12), W);
        // Scrolled by 80px, the second block starts 20px down the box.
        page.children
            .borrow_mut()
            .values_mut()
            .next()
            .unwrap()
            .scroll = (0.0, 80.0);
        let (pm, _) = page.render(200.0, 0.0);
        assert_eq!(px(&pm, 60, 25), G);
        assert_eq!(px(&pm, 60, 35), (0, 0, 255));
    }

    #[test]
    fn transform_and_opacity_apply_to_the_frame() {
        let site = site(&[("/child.html", "", GREEN)]);
        let body = format!(
            "<iframe src='child.html' style='{FRAME};opacity:0.5;\
             transform:translate(50px,20px)'></iframe>"
        );
        let (pm, _) = top(&body, &site).render(200.0, 0.0);
        assert_eq!(px(&pm, 25, 10), W);
        let (r, g, b) = px(&pm, 100, 45);
        assert!(r.abs_diff(128) <= 1 && g.abs_diff(192) <= 1 && b.abs_diff(128) <= 1);
    }

    #[test]
    fn resized_box_relays_out_the_child_without_reloading() {
        let child = "<body style='margin:0'><div style='height:20px;background:#008000'></div>";
        let site = site(&[("/child.html", "", child)]);
        let body = "<iframe src='child.html' style='display:block;border:0;width:50%;\
                    height:50px'></iframe>";
        let page = top(body, &site);
        let (pm, _) = page.render(200.0, 0.0);
        assert_eq!((px(&pm, 99, 10), px(&pm, 101, 10)), (G, W));
        let (pm, _) = page.render(300.0, 0.0);
        assert_eq!((px(&pm, 149, 10), px(&pm, 151, 10)), (G, W));
        assert_eq!(site.1.get(), 1);
        assert_eq!(
            page.children.borrow().values().next().unwrap().viewport,
            (150.0, 50.0)
        );
    }

    fn snapshot(
        element: NodeId,
        html: &str,
        frames: Vec<starfish_js::FrameSnapshot>,
    ) -> starfish_js::FrameSnapshot {
        let url = Url::parse("http://a.test/frame.html").unwrap();
        starfish_js::FrameSnapshot {
            element,
            url,
            doc: starfish_html::parse(html),
            frames,
            asker: None,
            live: None,
            fonts: None,
        }
    }

    fn iframe_of(doc: &Document) -> NodeId {
        let nodes = crate::subtree(doc, doc.root());
        let is_iframe = |n: &NodeId| doc.tag_name(*n) == Some("iframe");
        nodes.into_iter().find(is_iframe).unwrap()
    }

    #[test]
    fn snapshot_frame_is_built_without_loading_or_running_scripts() {
        let site = site(&[]);
        // The parent's `src` is what the script side loaded; the render must
        // not fetch it, and the snapshot's script must not run again.
        let mut page = top(
            &format!("<iframe src='frame.html' style='{FRAME}'></iframe>"),
            &site,
        );
        let inner = format!(
            "{GREEN}<script>document.body.style.background = '#ff0000'</script>\
             <iframe style='{FRAME};margin-top:10px'></iframe>"
        );
        let mut snap = snapshot(iframe_of(&page.doc), &inner, Vec::new());
        let nested = snapshot(
            iframe_of(&snap.doc),
            "<body style='background:#0000ff'>",
            Vec::new(),
        );
        snap.frames.push(nested);
        page.snapshots = vec![snap];
        let (pm, _) = page.render(200.0, 0.0);
        assert_eq!(px(&pm, 50, 5), G);
        assert_eq!(px(&pm, 50, 30), (0, 0, 255)); // the snapshot's own frame
        assert_eq!(site.1.get(), 0);
        let children = page.children.borrow();
        let child = children.values().next().unwrap();
        let url = Url::parse("http://a.test/frame.html").unwrap();
        assert!(child.source == Source::Snapshot(url, 0));
        assert_eq!(child.page.chain.len(), 2);
    }

    #[test]
    fn adopt_refreshes_a_snapshot_frame() {
        let site = site(&[]);
        let mut page = top(&format!("<iframe style='{FRAME}'></iframe>"), &site);
        let element = iframe_of(&page.doc);
        page.snapshots = vec![snapshot(element, GREEN, Vec::new())];
        let (pm, _) = page.render(200.0, 0.0);
        assert_eq!(px(&pm, 50, 25), G);
        assert!(!adopt(&mut page), "the same document: nothing to do");
        assert!(page.render_changed(200.0, 0.0).is_none());
        // The frame's scripts changed its document.
        let mut snap = snapshot(element, GREEN, Vec::new());
        let body = crate::subtree(&snap.doc, snap.doc.root())
            .into_iter()
            .find(|n| snap.doc.tag_name(*n) == Some("body"))
            .unwrap();
        snap.doc
            .set_attribute(body, "style", "margin:0;background:#0000ff");
        page.snapshots = vec![snap];
        assert!(adopt(&mut page));
        let (pm, _) = page.render_changed(200.0, 0.0).expect("the frame changed");
        assert_eq!(px(&pm, 50, 25), (0, 0, 255));
    }

    #[test]
    fn animated_child_keeps_the_parent_animated() {
        let anim =
            "<style>@keyframes k{from{background-color:#000000}to{background-color:#ffffff}}\
                    body{margin:0;animation:k 2s linear}</style><body>";
        let site = site(&[("/anim.html", "", anim), ("/still.html", "", GREEN)]);
        let page = top(
            &format!("<iframe src='anim.html' style='{FRAME}'></iframe>"),
            &site,
        );
        let (pm, info) = page.render(200.0, 0.0);
        assert!(info.animated);
        assert_eq!(px(&pm, 50, 25), (0, 0, 0));
        // The parent's own frame is current, the child's is not.
        let (pm, info) = page.render_changed(200.0, 1.0).expect("the child moved on");
        assert!(info.animated);
        let (r, ..) = px(&pm, 50, 25);
        assert!(r.abs_diff(128) <= 2, "{r}");
        assert_eq!(
            page.children
                .borrow()
                .values()
                .next()
                .unwrap()
                .page
                .full_renders
                .get(),
            2
        );
        assert!(page.render_changed(200.0, 1.0).is_none());

        let page = top(
            &format!("<iframe src='still.html' style='{FRAME}'></iframe>"),
            &site,
        );
        assert!(!page.render(200.0, 0.0).1.animated);
        assert!(page.render_changed(200.0, 1.0).is_none());
    }

    #[cfg(feature = "js")] // E104-M5
    #[test]
    fn live_child_timers_advance_with_the_parent() {
        let timer = "<body style='margin:0;background:#ff0000'><script>setTimeout(() => \
                     { document.body.style.background = '#008000' }, 500)</script>";
        let files = vec![("/timer.html", "", timer)];
        let site: std::rc::Rc<dyn ResourceLoader> =
            std::rc::Rc::new(Site(files, Default::default()));
        let html =
            format!("<body style='margin:0'><iframe src='timer.html' style='{FRAME}'></iframe>");
        let url = Url::parse("http://a.test/top.html").unwrap();
        let mut page = Page::load_live(&html, &url, 200.0, site, MediaPrefs::default());
        let (pm, _) = page.render(200.0, 0.0);
        assert_eq!(px(&pm, 50, 25), (255, 0, 0));
        assert!(!page.advance(0.1));
        assert!(page.render_changed(200.0, 0.0).is_none());
        assert!(page.advance(0.5), "the child's timer changed its document");
        let (pm, _) = page.render_changed(200.0, 0.0).expect("the child changed");
        assert_eq!(px(&pm, 50, 25), G);
    }

    #[test]
    fn frame_nodes_are_hit_in_the_content_box_and_a_sandbox_is_opaque() {
        let link = "<body style='margin:0'>\
                    <a href='x.html' style='display:block;width:40px;height:20px'>a</a>";
        let site = site(&[("/child.html", "", link)]);
        let frame =
            format!("<iframe sandbox src='child.html' style='{FRAME};margin:10px 0 0 30px'>");
        let page = top(&frame, &site);
        let (_, info) = page.render(200.0, 0.0);
        // E99-M5: the frame's link and its box, in the page's space.
        let (rect, url) = info.links.last().unwrap();
        assert_eq!(
            (rect.x, rect.y, rect.width, rect.height),
            (30.0, 10.0, 40.0, 20.0)
        );
        assert_eq!(url.as_str(), "http://a.test/x.html");
        let (hit, node) = info.hit.last().unwrap();
        assert_eq!((hit.x, hit.y), (30.0, 10.0));
        let (element, inner) = node_of(&page, *node).expect("a handle");
        assert_eq!(element, iframe_of(&page.doc));
        // The handle answers for the frame's node.
        assert_eq!(page.focusable_ancestor(*node), Some(*node));
        assert!(peek(&page, *node, |p, n| p.doc.tag_name(n) == Some("a")
            && n == inner)
        .unwrap());
        assert_eq!(page.children.borrow()[&element].origin, "null");
    }

    #[test]
    fn page_without_frames_keeps_no_children() {
        let site = site(&[]);
        let page = top("<embed src='x' width=50 height=50><p>text</p>", &site);
        let (pm, _) = page.render(200.0, 0.0);
        assert!(page.children.borrow().is_empty());
        assert_eq!(
            px(&pm, 0, 0),
            (0x80, 0x80, 0x80),
            "<embed> keeps its placeholder"
        );
        assert_eq!(page.canvas(), tiny_skia::Color::WHITE);
    }
}
