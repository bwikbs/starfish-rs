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

use starfish_dom::{Document, NodeId};
use starfish_layout::{BoxKind, BoxStyleRef, LayoutBox, Rect};
use starfish_net::csp::Csp;
use starfish_net::{Resource, Url};
use starfish_style::StyledTree;
use tiny_skia::Pixmap;

use crate::image_store::{DecodedImage, ImageStore};
use crate::{Page, PageInfo};

/// Frames nested deeper than this stay empty.
const MAX_DEPTH: usize = 8;

/// One `<iframe>`'s nested document.
pub(crate) struct ChildFrame<'a> {
    /// The nested document as a page of its own.
    pub page: Page<'a>,
    /// The size it was last rendered for: the iframe's content box (CSS px).
    // shortcut: only the width reaches the child's layout — its `vh`, `@media
    // (height)` and `html { height: 100% }` see the engine-wide 4:3 viewport
    // (`Viewport::from_width`); thread a viewport height through style and
    // layout when framed pages depend on it.
    pub viewport: (f32, f32),
    /// Its origin, serialized (`"null"` for an opaque one: `data:`, `file:`,
    /// a refused frame) — what cross-frame script access is checked against.
    /// `about:blank` and `srcdoc` frames have their parent's.
    // shortcut: `sandbox` does not make it opaque yet; E99-M5 does.
    #[allow(dead_code)] // E99-M3 / M5 read it
    pub origin: String,
    /// E99-M2: how far the document is scrolled inside the box (CSS px);
    /// nothing moves it until E99-M5 routes the wheel to frames.
    pub scroll: (f32, f32),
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
    /// The script side loaded it (`FrameSnapshot`), at this URL.
    Snapshot(Url),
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

/// The name a child frame's pixels have in its parent's image store.
pub(crate) fn frame_key(element: NodeId) -> String {
    format!("starfish-frame:{}", element.index())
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
            Some(s) => Source::Snapshot(s.url.clone()),
            None => Source::Attrs(attr("srcdoc"), attr("src")),
        };
        if children.get(&id).is_none_or(|c| c.source != source) {
            let (child, origin) = match (snapshot, &source) {
                (Some(s), _) => (from_snapshot(page, s), origin(&s.url, &page.chain)),
                (None, Source::Attrs(srcdoc, src)) => {
                    load(page, srcdoc.as_deref(), src.as_deref(), rect.width)
                }
                (None, Source::Snapshot(_)) => unreachable!("a snapshot source has a snapshot"),
            };
            let (viewport, scroll) = ((rect.width, rect.height), (0.0, 0.0));
            let (shown, pending, animated) = (None, None, false);
            let frame = ChildFrame {
                page: child,
                viewport,
                origin,
                scroll,
                source,
                shown,
                pending,
                animated,
            };
            children.insert(id, frame);
        }
        let child = children.get_mut(&id).expect("inserted above");
        child.viewport = (rect.width, rect.height);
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
            let canvas = child.page.last_canvas().to_color_u8();
            let image = crop(&pixmap, child.scroll, child.viewport, canvas);
            images.put(&frame_key(id), image);
            (child.shown, child.animated) = (Some(at), info.animated);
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
        any |= child.pending.is_some();
    }
    any
}

/// E99-M2: `Page::advance` for the child frames; whether one changed.
pub(crate) fn advance(page: &mut Page<'_>, seconds: f32) -> bool {
    let children = page.children.get_mut().values_mut();
    children.fold(false, |any, c| c.page.advance(seconds) | any)
}

/// E99-M2: take the frames of a live page from its script context again and
/// refresh the child pages built from them; whether a frame changed (the
/// page needs a render).
// shortcut: every snapshot is a copy of its frame's document, taken after
// each event and timer tick of a page with script-side frames; have the
// script side report per-frame versions if such pages lag.
pub(crate) fn resync(page: &mut Page<'_>) -> bool {
    let Some(session) = &page.session else {
        return false;
    };
    let snapshots = session.frames();
    if snapshots.is_empty() && page.snapshots.is_empty() {
        return false;
    }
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
        if child.source != Source::Snapshot(snap.url.clone()) {
            changed = true; // navigated: the next render replaces it
            continue;
        }
        // shortcut: a frame reloaded at the same URL whose new document has
        // the old one's mutation count is missed; compare a document identity
        // when the script side exposes one.
        if child.page.doc.mutation_version() != snap.doc.mutation_version() {
            child.page.doc = snap.doc.clone();
            child.page.sync();
            changed = true;
        }
        child.page.snapshots = snap.frames.clone();
        changed |= adopt(&mut child.page);
    }
    changed
}

impl ChildFrame<'_> {
    /// The pixel rows of the document the box shows.
    fn rows(&self) -> std::ops::Range<u32> {
        let top = self.scroll.1.max(0.0) as u32;
        top..top + self.viewport.1.round() as u32
    }
}

/// The colour of a frame document's canvas (CSS Backgrounds 3 §2.11.2): the
/// root element's background colour, else `<body>`'s; transparent with
/// neither, so the embedding page shows through.
// shortcut: the colour only — a root / body background image covers its own
// box, not the canvas (top-level pages have no canvas propagation at all),
// and a translucent colour is painted twice where that box is; propagate the
// whole background in the display list when a framed page shows the gap.
pub(crate) fn canvas(doc: &Document, styled: &StyledTree) -> tiny_skia::Color {
    let children = |n: Option<NodeId>| n.map(|n| doc.children(n)).unwrap_or_default();
    let root = children(Some(doc.root()))
        .into_iter()
        .find(|n| doc.is_root_element(*n));
    let body = children(root)
        .into_iter()
        .find(|n| doc.tag_name(*n) == Some("body"));
    let colors = [root, body]
        .into_iter()
        .flatten()
        .filter_map(|n| styled.get(n));
    let color = colors.map(|s| s.background_color).find(|c| c.a != 0);
    color.map_or(tiny_skia::Color::TRANSPARENT, |c| {
        tiny_skia::Color::from_rgba8(c.r, c.g, c.b, c.a)
    })
}

/// The part of a child's render its box shows, as an image the size of the
/// box: where the document ends, its `canvas` colour goes on.
fn crop(
    pixmap: &Pixmap,
    scroll: (f32, f32),
    viewport: (f32, f32),
    canvas: tiny_skia::ColorU8,
) -> DecodedImage {
    let (width, height) = (viewport.0.round() as u32, viewport.1.round() as u32);
    let x = (scroll.0.max(0.0) as u32).min(pixmap.width());
    let y = (scroll.1.max(0.0) as u32).min(pixmap.height());
    let (w, h) = (
        width.min(pixmap.width() - x),
        height.min(pixmap.height() - y),
    );
    let canvas = [canvas.red(), canvas.green(), canvas.blue(), canvas.alpha()];
    let mut rgba = canvas.repeat((width * height) as usize);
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
    DecodedImage {
        width,
        height,
        rgba,
        orientation: 1,
    }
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
    Page::from_document(
        doc.clone(),
        doc,
        chain,
        base,
        frames,
        page.loader.clone(),
        page.prefs,
    )
}

/// Load the document of an iframe with these `srcdoc` / `src` attributes
/// (HTML "process the iframe attributes") for a box `width` wide; an empty
/// document when it has none, may not be loaded or fails to load. Returns
/// it with its origin.
// shortcut: `sandbox`, `loading=lazy` (loads at once), `referrerpolicy` and
// `allow` are ignored; `javascript:` URLs give an empty document; a
// `text/plain` (or other non-HTML, non-image) response is parsed as HTML; a
// `#fragment` does not scroll the frame; what the frame's scripts ask the
// embedder for (`Page::take_requests`: navigation) is dropped.
// E99-M5 owns `sandbox` and navigation; do the rest when a page or list
// needs it.
fn load<'a>(
    page: &Page<'a>,
    srcdoc: Option<&str>,
    src: Option<&str>,
    width: f32,
) -> (Page<'a>, String) {
    let open = |html: &str, doc: (&'static str, &[(String, String)]), url: &Url| {
        // An `about:` document resolves URLs against its parent's base.
        let about = (url.scheme() == "about").then_some(&page.base);
        let (loader, live) = (page.loader.clone(), page.live.clone());
        let frame = (&page.chain[..], about);
        Page::load_with(html, doc, url, width, loader, live, page.prefs, frame)
    };
    let blank = Url::parse("about:blank").expect("static URL");
    let empty = || (open("", ("UTF-8", &[]), &blank), "null".to_string());
    if page.chain.len() > MAX_DEPTH {
        return empty();
    }
    if let Some(html) = srcdoc {
        let url = Url::parse("about:srcdoc").expect("static URL");
        return (open(html, ("UTF-8", &[]), &url), origin(&url, &page.chain));
    }
    let url = src
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .and_then(|s| page.base.join(s).ok())
        .filter(|u| !matches!(u.scheme(), "about" | "javascript"));
    let Some(url) = url else {
        return (
            open("", ("UTF-8", &[]), &blank),
            origin(&blank, &page.chain),
        );
    };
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
    let Ok(res) = page.loader.fetch(&url) else {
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
    (child, origin(&url, &page.chain))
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
        assert!(child.source == Source::Snapshot(Url::parse("http://a.test/frame.html").unwrap()));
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
        assert_eq!(page.last_canvas(), tiny_skia::Color::WHITE);
    }
}
