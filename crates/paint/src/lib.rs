//! starfish-paint (M5) — rasterize a laid-out page to an RGBA pixmap / PNG.
//!
//! Pipeline: HTML → DOM → inline `<style>` CSS → styled tree → layout (driven
//! by the embedded DejaVu metrics) → display list → tiny-skia raster. See
//! `docs/design/M5-paint.md`.

mod background; // E108-M9
mod border; // E108-M9
mod border_image;
mod decoration;
mod svg_viewport;
mod display;
mod editing; // E101-M4
mod font;
mod frames; // E99-M1
mod glyph; // E104-M3
mod gradient; // E108-M9
mod image_store;
mod raster;
mod shift;
mod incremental; // E103-M1
mod lru; // E104-M3
mod native; // E159-M4
mod order; // E108-M7
mod pasted; // E192-M2
mod scene; // E148-M2
mod memory; // E104-M2
mod paint_only; // E103-M5
mod perspective; // E148-M2
mod mutation; // E103-M2
#[cfg(not(feature = "js"))] // E104-M5: `starfish_js` without the `js` feature
mod nojs;
#[cfg(not(feature = "js"))]
use nojs as starfish_js;
mod select; // E101-M5
mod selection; // E101-M2
mod shape;
mod smil; // E100-M3
mod svg_filter; // E100-M1
mod drag; // E179-M1
mod svg_hit; // E156-M3
pub(crate) use starfish_layout::svg_path;
mod svg_clip;
mod svg_text; // E160-M3
mod textsel; // E101-M3
mod sane; // E152-M2
mod transition; // E234-M4
mod web_font; // E152-M3
#[cfg(feature = "web-fonts")]
mod woff; // E152-M1

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use starfish_css::Stylesheet;
use starfish_dom::{char_to_utf16, utf16_to_char}; // E101-M3
use starfish_layout::{in_inline, Map, Place}; // E148-M2
use starfish_layout::{form_control_kind, input_display, layout, BoxKind, FontQuery, FormControl};
use starfish_style::{
    style_tree_containers, style_tree_vp, BgImage, ComputedStyle, Content,
    PointerEvents, PseudoElement, Viewport,
};

pub use display::PaintCmd;
pub use font::{FontDb, FontMeasurer, GlyphBitmap};
pub use image_store::{DecodedImage, ImageStore};
pub use select::SelectOption; // E101-M5
pub use shape::ShapedGlyph;
pub use starfish_dom::{Fires, Pointer, PointerType, TouchPoint}; // E177
pub use starfish_style::TouchAction;
pub use starfish_dom::{DocSelection, Document, Interaction, NodeId, NodeKind, Position};
pub use starfish_dom::MemoryReport; // E104-M1
use starfish_dom::SheetFile;
pub use incremental::{assert_incremental_eq, Mutation}; // E103-M1
pub use starfish_js::{ConsoleLevel, HostRequest};
pub use starfish_js::{Clipboard, MemoryClipboard}; // E101-M3
#[cfg(feature = "js")] // E105-M2
pub use starfish_js::{
    with_setup, Argument, EvalOptions, Evaluated, EventOutcome, Json, Property, RemoteValue,
    ScriptSession, Setup, USER_AGENT,
};
#[cfg(feature = "js")] // E129-M1
pub use starfish_js::set_test_rendered;
pub use starfish_layout::{LayoutBox, Rect};
pub use starfish_net::{
    CachingLoader, DataLoader, LoadError, LocalLoader, ResourceLoader, RouterLoader, Url,
};
pub use starfish_style::{BlendMode, FilterFn, StyledTree};
pub use starfish_style::{ColorScheme, MediaPrefs, PointerKind};
pub use tiny_skia::Pixmap;

use display::build_display_list;
use raster::{rasterize, rasterize_rows_on};
use starfish_net::csp::{Asker, Csp};
use starfish_net::fetch::{Client, Load};

/// Upper bound on rasterized pixmap dimensions. Caps allocation from extreme,
/// huge, or non-finite (NaN/∞) inputs reaching the f32→u32 conversion below.
/// 20000² × 4 bytes ≈ 1.6 GiB worst case — large but bounded and non-panicking.
const MAX_DIMENSION: u32 = 20_000;

/// Convert a possibly non-finite / out-of-range layout dimension (in px) to a
/// pixmap dimension clamped to `[1, MAX_DIMENSION]`. NaN and negatives map to 1.
fn clamp_dimension(px: f32) -> u32 {
    if !px.is_finite() || px < 1.0 {
        return 1;
    }
    (px.round() as i64).clamp(1, MAX_DIMENSION as i64) as u32
}

/// Walk the DOM in document order, building the author `Vec<Stylesheet>`: for
/// each `<style>` parse its text, for each `<link rel="stylesheet" href>`
/// resolve `href` against `base`, fetch via `loader`, and parse the bytes as
/// UTF-8 CSS. One stylesheet per node, in the order encountered → the cascade
/// order `style_tree` consumes (later sheet wins same-specificity ties).
///
/// A `<link>` with no/empty `href`, a bad URL, or a failed fetch is skipped (no
/// panic, no sheet added) — the page still renders with the rest.
fn collect_author_sheets(
    doc: &Document,
    base: &Url,
    loader: &dyn ResourceLoader,
) -> Vec<Stylesheet> {
    let mut sheets = Vec::new();
    let csp = &Csp::of(doc.csp()); // E102-M5
    let imports = &guarded(doc, base, loader, "style-src"); // E145-M3
    let mut preferred = None; // E231-M3
    let mut stack = vec![doc.root()];
    // DFS; children are pushed reversed so we visit them in document order.
    while let Some(id) = stack.pop() {
        let from = sheets.len();
        match doc.tag_name(id) {
            Some("style") => {
                let mut css = String::new();
                let mut text = String::new(); // E102-M5: for a hash source
                for c in doc.children(id) {
                    if let NodeKind::Text(t) = doc.kind(c) {
                        css.push_str(t);
                        css.push('\n');
                        text.push_str(t);
                    }
                }
                let nonce = doc.get_attribute(id, "nonce");
                if !csp.allows_inline("style-src", nonce, Some(&text), true) {
                    continue; // E102-M5 (a <style> has only text children)
                }
                // E108-M3: rules the CSSOM changed, while the text is the same.
                if let Some((_, now)) = doc.cssom().rewritten.get(&id).filter(|(s, _)| *s == text) {
                    css = now.to_string();
                }
                if !doc.sheet_applies(id, &mut preferred) {
                    continue;
                }
                let sheet = starfish_css::parse_stylesheet(&css);
                push_with_imports(&mut sheets, sheet, base, imports, doc.encoding(), csp, 0);
            }
            // E104-M5: no script runs in this build, so the fallback shows (the
            // UA sheet hides it); first, for the page's own rules to win.
            Some("noscript") if cfg!(not(feature = "js")) => {
                sheets.insert(0, starfish_css::parse_stylesheet("noscript { display: inline }"));
            }
            Some("link") if links_sheet(doc, id) && doc.sheet_applies(id, &mut preferred) => {
                let href = doc.get_attribute(id, "href").unwrap_or("");
                let rewritten = doc.cssom().rewritten.get(&id).filter(|(s, _)| s == href);
                if let Some((_, css)) = rewritten {
                    let at = base.join(href).unwrap_or_else(|_| base.clone()); // E152-M1
                    sheets.push(parse_sheet_at(css, &at, Vec::new())); // E108-M3
                } else if let Some((sheet, url)) = load_link_sheet(doc, id, base, loader, csp) {
                    push_with_imports(&mut sheets, sheet, &url, imports, doc.encoding(), csp, 0);
                }
            }
            _ => {}
        }
        sheets[from.min(sheets.len())..].iter().for_each(|s| s.owner.set(Some(id.index()))); // E205-M1
        // E151-M5: with those it imports.
        if let Some(m) = doc.get_attribute(id, "media").filter(|_| sheets.len() > from) {
            let sheets = sheets[from..].iter_mut();
            sheets.for_each(|s| s.media = Some(starfish_css::parse_media_query(m)));
        }
        for c in doc.children(id).into_iter().rev() {
            stack.push(c);
        }
    }
    // E108-M3: the adopted sheets come after the document's own.
    let adopted = doc.cssom().adopted.get(&doc.root()).into_iter().flatten();
    sheets.extend(adopted.map(|css| starfish_css::parse_stylesheet(css)));
    // E228-M2: what scripts registered wins over any `@property`.
    if !doc.cssom().registered.is_empty() {
        let mut sheet = starfish_css::parse_stylesheet("");
        sheet.property_rules.extend(doc.cssom().registered.iter().cloned().map(|p| starfish_css::PropertyRule {
            name: p.name,
            syntax: p.syntax,
            inherits: p.inherits,
            initial: p.initial,
        }));
        sheets.push(sheet);
    }
    // E234-M4
    if let Some(t) = doc.transition() {
        let mut sheet = starfish_css::parse_stylesheet(&t.css);
        sheet.user_agent = true;
        sheets.push(sheet);
    }
    doc.set_shadow_sheets(shadow_sheets(doc, base, loader, imports, csp));
    sheets
}

/// E230-M2: the files of the sheets in shadow trees that are more than the text of a
/// `<style>` there.
fn shadow_sheets(
    doc: &Document,
    base: &Url,
    loader: &dyn ResourceLoader,
    imports: &Guarded,
    csp: &Csp,
) -> std::collections::HashMap<NodeId, std::rc::Rc<[SheetFile]>> {
    let mut out = std::collections::HashMap::new();
    for id in mutation::shadow_sheet_nodes(doc) {
        let mut files = Vec::new();
        let source = match doc.tag_name(id) {
            Some("link") => doc.get_attribute(id, "href").unwrap_or("").to_string(),
            _ => style_text(doc, id),
        };
        let rewritten = doc.cssom().rewritten.get(&id).filter(|(s, _)| *s == source);
        let now = rewritten.map(|(_, css)| css.to_string());
        let link = doc.tag_name(id) == Some("link");
        let nonce = doc.get_attribute(id, "nonce");
        let sheet = match now {
            _ if !doc.sheet_applies(id, &mut None) => None,
            _ if !link && !csp.allows_inline("style-src", nonce, Some(&source), true) => None,
            Some(css) => Some((css, link.then(|| base.join(&source).ok()).flatten().unwrap_or_else(|| base.clone()))),
            None if link => load_link_text(doc, id, base, loader, csp),
            None => Some((source, base.clone())),
        };
        if let Some((css, url)) = sheet {
            sheet_files(&mut files, css, None, &url, imports, (doc.encoding(), csp), 0);
        }
        out.insert(id, files.into());
    }
    out
}

/// E230-M2: puts the sheet `css` of `url` into `files`, and after it those it imports.
fn sheet_files(
    files: &mut Vec<SheetFile>,
    css: String,
    from: Option<(usize, usize)>,
    url: &Url,
    loader: &Guarded,
    (encoding, csp): (&str, &Csp),
    depth: usize,
) {
    let css = starfish_css::absolute_urls(&css, |to| url.join(to).ok().map(String::from));
    let imports = match depth < 8 && mutation::imports(&css) {
        true => starfish_css::parse_stylesheet(&css).imports,
        false => Vec::new(),
    };
    let at = files.len();
    files.push(SheetFile { css, from });
    for (i, import) in imports.iter().enumerate() {
        let Ok(to) = url.join(import.url.trim()) else { continue };
        if let Some((css, url)) = Some(to).filter(|u| csp.allows_url("style-src", u, None)).and_then(|u| import_text(u, loader, encoding)) {
            sheet_files(files, css, Some((at, i)), &url, loader, (encoding, csp), depth + 1);
        }
    }
}

/// The text of a `<style>`.
fn style_text(doc: &Document, id: NodeId) -> String {
    let texts = doc.children(id).into_iter().filter_map(|c| match doc.kind(c) {
        NodeKind::Text(t) => Some(t.as_str()),
        _ => None,
    });
    texts.collect()
}

/// E102-M5: the policies `doc` enforces — each `Content-Security-Policy`
/// header value (a `,` separates policies), then each `<meta http-equiv>` in
/// `<head>` — and drop the `style=""` attributes they block.
// shortcut: `<meta>` policies are read once, after parsing (one a script
// inserts later is ignored, as is a `Report-Only` header: nothing is
// reported); and a blocked `style=""` attribute is removed from the DOM, not
// kept unapplied, so `getAttribute('style')` sees null.
// E143-M9: `inherited` come before them.
fn apply_csp(
    doc: &mut Document,
    url: &Url,
    headers: &[(String, String)],
    inherited: &[String],
) {
    let named = headers
        .iter()
        .filter(|(n, _)| n.eq_ignore_ascii_case("content-security-policy"));
    let mut policies: Vec<String> = named
        .flat_map(|(_, v)| v.split(','))
        .map(str::to_string)
        .collect();
    policies.splice(0..0, inherited.iter().cloned());
    for n in subtree(doc, doc.root()) {
        let in_head = doc
            .parent(n)
            .is_some_and(|p| doc.tag_name(p) == Some("head"));
        let csp = doc.get_attribute(n, "http-equiv");
        if in_head
            && doc.tag_name(n) == Some("meta")
            && csp.is_some_and(|v| v.trim().eq_ignore_ascii_case("content-security-policy"))
        {
            policies.extend(doc.get_attribute(n, "content").map(str::to_string));
        }
    }
    doc.set_csp(url.to_string(), policies);
    if !Csp::of(doc.csp()).allows_inline("style-src", None, None, true) {
        for n in subtree(doc, doc.root()) {
            doc.remove_attribute(n, "style");
        }
    }
}

/// E145-M3: who `doc` is for the network (`url`: when no loader said its own).
fn client_of(doc: &Document, url: &Url) -> Client {
    let own = doc.own_url().and_then(|u| Url::parse(u).ok());
    Client::of(own.as_ref().unwrap_or(url), &Csp::of(doc.csp()), doc.in_secure())
}

/// E231-M8: the URL of `doc`, when it is in quirks mode.
fn quirks_of(doc: &Document, base: &Url) -> Option<Url> {
    let own = || doc.own_url().and_then(|u| Url::parse(u).ok()).unwrap_or_else(|| base.clone());
    (doc.mode() == starfish_dom::DocumentMode::Quirks).then(own)
}

/// E145-M3: a loader that gives a document only what it may load as `directive`, for
/// code that knows no element. (An image says by its key how it is asked for.)
struct Guarded<'a> {
    loader: &'a dyn ResourceLoader,
    client: Client,
    csp: Csp,
    directive: &'static str,
    quirks: Option<Url>, // E231-M8
}

/// E145-M3: `loader` for what `doc` loads as `directive`.
fn guarded<'a>(
    doc: &Document,
    base: &Url,
    loader: &'a dyn ResourceLoader,
    directive: &'static str,
) -> Guarded<'a> {
    let (client, csp) = (client_of(doc, base), Csp::of(doc.csp()));
    Guarded { loader, client, csp, directive, quirks: quirks_of(doc, base) }
}

impl Guarded<'_> {
    fn ask<'b>(&'b self, url: &'b Url, crossorigin: Option<&'b str>) -> Load<'b> {
        Load { crossorigin, ..Load::plain(&self.client, &self.csp, self.directive, url) }
    }
}

impl ResourceLoader for Guarded<'_> {
    fn fetch(&self, key: &Url) -> Result<starfish_net::Resource, LoadError> {
        let (url, crossorigin) = starfish_layout::image_file(key.as_str());
        let url = Url::parse(url).map_err(LoadError::BadUrl)?;
        starfish_net::fetch::load(self.loader, &self.ask(&url, crossorigin)).map(|(res, _)| res)
    }

    fn document(
        &self,
        url: &Url,
        _may: &dyn Fn(&Url) -> bool,
    ) -> Result<starfish_net::Resource, LoadError> {
        let ask = self.ask(url, None);
        if !ask.may(url, false) {
            return Err(LoadError::Network(format!("not allowed to load: {url}")));
        }
        self.loader.document(url, &|to| ask.may(to, true))
    }

    fn post(
        &self,
        url: &Url,
        content_type: &str,
        body: &[u8],
    ) -> Result<starfish_net::Resource, LoadError> {
        let ask = self.ask(url, None);
        if !ask.may(url, false) {
            return Err(LoadError::Network(format!("not allowed to load: {url}")));
        }
        self.loader.post_if(url, content_type, body, &|to| ask.may(to, true))
    }

    fn prefetch(&self, keys: &[Url]) {
        let files = keys.iter().map(|k| starfish_layout::image_file(k.as_str()));
        let files = files.filter_map(|(u, cors)| Some((Url::parse(u).ok()?, cors)));
        let files: Vec<_> = files.collect();
        let asks: Vec<Load> = files.iter().map(|(url, cors)| self.ask(url, *cors)).collect();
        starfish_net::fetch::prefetch(self.loader, &asks);
    }
}

/// E90-M7: the document base URL (HTML §2.4.1): the first `<base href>` in
/// tree order resolved against the document's URL `url`, else `url`.
fn document_base(doc: &Document, url: &Url) -> Url {
    let href = subtree(doc, doc.root())
        .into_iter()
        .filter(|&n| doc.tag_name(n) == Some("base"))
        .find_map(|n| doc.get_attribute(n, "href"));
    href.and_then(|h| url.join(h).ok())
        .unwrap_or_else(|| url.clone())
}

/// E90-M7: have a caching loader fetch together, up front, what the sequential
/// load pass fetches from the parsed document — `<link rel=stylesheet>`, classic
/// `<script src>` (E91-M5: `starfish_js` resolves it against `<base href>` too)
/// and `<img>` against `base`.
fn prefetch_subresources(doc: &Document, base: &Url, vp: Viewport, loader: &dyn ResourceLoader) {
    let mut out: Vec<(Url, &str, NodeId)> = Vec::new();
    let (client, csp) = (&client_of(doc, base), &Csp::of(doc.csp()));
    for n in subtree(doc, doc.root()) {
        let attr = |a| doc.get_attribute(n, a).map(|s| s.trim().to_string());
        let classic = |t: &str| {
            let t = t.trim().to_ascii_lowercase();
            t.is_empty() || t.ends_with("javascript") || t.ends_with("ecmascript")
        };
        let (src, directive) = match doc.tag_name(n) {
            Some("link") if links_sheet(doc, n) => {
                (attr("href"), "style-src")
            }
            // E147-M3: not what is for browsers without modules.
            Some("script") if doc.get_attribute(n, "nomodule").is_some() => continue,
            Some("script") if doc.get_attribute(n, "type").is_none_or(classic) => {
                (attr("src"), "script-src")
            }
            _ if doc.is_image(n) => {
                let dpr = starfish_layout::DEVICE_PIXEL_RATIO;
                (starfish_layout::resolve_img_src(doc, n, vp, dpr), "img-src")
            }
            _ => continue,
        };
        let url = src.filter(|s| !s.is_empty()).and_then(|s| base.join(&s).ok());
        out.extend(url.map(|u| (u, directive, n)));
    }
    // E145-M7: each as it is loaded later. (E102-M5: what CSP blocks is not requested.)
    let asks = out.iter().map(|(url, directive, n)| Load {
        nonce: doc.get_attribute(*n, "nonce"),
        crossorigin: doc.get_attribute(*n, "crossorigin"),
        ..Load::plain(client, csp, directive, url)
    });
    starfish_net::fetch::prefetch(loader, &asks.collect::<Vec<_>>());
}

/// E143-M7: whether `<link>` `id` is a style sheet: by its `rel`, unless its
/// `type` names something else.
fn links_sheet(doc: &Document, id: NodeId) -> bool {
    rel_is_stylesheet(doc.get_attribute(id, "rel"))
        && doc.get_attribute(id, "type").is_none_or(|t| {
            t.trim().is_empty() || t.trim().eq_ignore_ascii_case("text/css")
        })
}

/// `rel` is a space-separated token list; match the `stylesheet` keyword
/// case-insensitively (e.g. `rel="stylesheet"`, `rel="StyleSheet"`).
fn rel_is_stylesheet(rel: Option<&str>) -> bool {
    rel.is_some_and(|r| {
        r.split_ascii_whitespace()
            .any(|t| t.eq_ignore_ascii_case("stylesheet"))
    })
}

/// E107-M1: push `sheet` after the sheets it `@import`s (fetched against
/// `url`, the sheet's own URL, recursively). A failed fetch is skipped.
/// shortcut: import cycles stop only at the depth cap.
/// E98-M2: imports without a charset decode with `encoding` (the document's).
/// shortcut: the spec falls back to the importing sheet's encoding; pass it
/// down if a legacy site mixes encodings across `@import`s.
fn push_with_imports(
    sheets: &mut Vec<Stylesheet>,
    sheet: Stylesheet,
    url: &Url,
    loader: &Guarded,
    encoding: &str,
    csp: &Csp,
    depth: usize,
) {
    if depth < 8 {
        let found = sheet.imports.iter().filter_map(|i| Some((i, url.join(i.url.trim()).ok()?)));
        let found = found.filter(|(_, u)| csp.allows_url("style-src", u, None)); // E102-M5
        let found: Vec<_> = found.collect();
        // E171-M4: all at once.
        let asks: Vec<_> = found.iter().map(|(_, u)| loader.ask(u, None)).collect();
        starfish_net::fetch::prefetch(loader.loader, &asks);
        for (import, import_url) in found {
            if let Some((css, at)) = import_text(import_url, loader, encoding) {
                let scopes = sheet.scopes.iter().chain(&import.scope).cloned().collect();
                let imported = parse_sheet_at(&css, &at, scopes).imported(&sheet, import);
                push_with_imports(sheets, imported, &at, loader, encoding, csp, depth + 1);
            }
        }
    }
    sheets.push(sheet);
}

/// The text of an imported sheet, and the URL it came from.
fn import_text(url: Url, loader: &Guarded, encoding: &str) -> Option<(String, Url)> {
    let res = loader.fetch(&url).ok().filter(|r| !r.refused_as_sheet(&url, loader.quirks.as_ref()))?;
    let css = starfish_net::decode_subresource(&res.bytes, res.content_type.as_deref(), encoding); // E98-M2
    Some((css, res.final_url.unwrap_or(url)))
}

/// [`load_link_text`], parsed.
fn load_link_sheet(
    doc: &Document,
    id: NodeId,
    base: &Url,
    loader: &dyn ResourceLoader,
    csp: &Csp,
) -> Option<(Stylesheet, Url)> {
    let (css, at) = load_link_text(doc, id, base, loader, csp)?;
    Some((parse_sheet_at(&css, &at, Vec::new()), at))
}

/// Resolve + fetch one linked stylesheet: its text, with the URL it came from.
/// `None` on any failure (skip). E98-M2: decoded with `<link charset>`, else
/// the document's encoding, as the fallback.
/// shortcut: an unknown `charset` label falls to UTF-8, not the document's;
/// check the label first if a page relies on it.
fn load_link_text(
    doc: &Document,
    id: NodeId,
    base: &Url,
    loader: &dyn ResourceLoader,
    csp: &Csp,
) -> Option<(String, Url)> {
    let href = doc.get_attribute(id, "href")?.trim();
    if href.is_empty() {
        return None;
    }
    // E102-M5: CSP style-src, and `nosniff` needs `text/css`.
    let url = base.join(href).ok()?; // BadUrl → skip
    // E145-M3: redirects, `crossorigin` and `integrity`.
    let client = client_of(doc, base);
    let ask = Load {
        nonce: doc.get_attribute(id, "nonce"),
        crossorigin: doc.get_attribute(id, "crossorigin"),
        integrity: doc.get_attribute(id, "integrity"),
        ..Load::plain(&client, csp, "style-src", &url)
    };
    let (res, _) = starfish_net::fetch::load(loader, &ask).ok()?; // refused or missing → skip
    if res.refused_as_sheet(&url, quirks_of(doc, base).as_ref()) {
        return None;
    }
    let fallback = doc.get_attribute(id, "charset").unwrap_or(doc.encoding());
    let css = starfish_net::decode_subresource(&res.bytes, res.content_type.as_deref(), fallback);
    let at = res.final_url.unwrap_or(url);
    Some((css, at))
}

/// E152-M1: the sheet `css`, of a file at `url`: what it names is found from there.
fn parse_sheet_at(css: &str, url: &Url, scopes: Vec<String>) -> Stylesheet {
    let join = |to: &str| url.join(to).ok().map(String::from);
    starfish_css::parse_scoped_stylesheet(&starfish_css::absolute_urls(css, join), scopes)
}

/// E152-M3: `fonts` has the `@font-face` rules of these sheets now. Their files are
/// loaded when text needs them (`Page::load_fonts`).
// E104-M5: without `web-fonts` a family falls back to the next one.
fn set_font_faces(fonts: &FontDb, sheets: &[Stylesheet], base: &Url) {
    if let Some(web) = starfish_layout::TextMeasurer::web_fonts(fonts) {
        let join = |url: &str| base.join(url).ok().map(String::from);
        web.set_rules(starfish_css::font_faces(sheets, join));
    }
}

/// E152-M3: load the fonts text was measured without; whether there were any, and it
/// has to be measured again.
fn load_fonts(fonts: &FontDb, doc: &Document, base: &Url, loader: &dyn ResourceLoader) -> bool {
    let Some(web) = starfish_layout::TextMeasurer::web_fonts(fonts).filter(|w| w.waits()) else {
        return false;
    };
    let (client, csp) = (client_of(doc, base), Csp::of(doc.csp()));
    web.load(&|urls| starfish_net::fetch::fonts(loader, &client, &csp, urls));
    true
}

/// Pre-pass: decode every `<img src>` in the document into `images` so layout
/// and paint can read intrinsic sizes / pixels immutably (E2-M4 §3.2).
fn decode_images(doc: &Document, styled: &StyledTree, vp: Viewport, images: &mut ImageStore<'_>) {
    let csp = Csp::of(doc.csp());
    let mut srcs: Vec<String> = Vec::new();
    let mut stack = vec![doc.root()];
    while let Some(id) = stack.pop() {
        let named = |src: String| styled.get(id).map_or(src.clone(), |s| s.image_src(src)); // E108-M9
        // E16-M2: decode each element's `background-image: url(...)` layers (and
        // the same for ::before/::after pseudo backgrounds) so the painter can
        // peek their pixels.
        for src in bg_url_srcs(styled.get(id))
            .chain(bg_url_srcs(styled.pseudo_style(id, PseudoElement::Before)))
            .chain(bg_url_srcs(styled.pseudo_style(id, PseudoElement::After)))
            // E115-M2
            .chain(bg_url_srcs(styled.pseudo_style(id, PseudoElement::FirstLetter)))
        {
            srcs.push(src);
        }
        // E53-M1: decode a `list-style-image: url(...)` so the list marker can
        // blit it (and the box tree can pick the image marker over the bullet).
        if let Some(src) = styled.get(id).and_then(|s| s.list_style_image.as_deref()) {
            srcs.push(src.to_string());
        }
        // E53-M2: decode a `content: url(...)` on a `::before`/`::after` pseudo so
        // the generated image replaced box can be blitted.
        for side in [PseudoElement::Before, PseudoElement::After, PseudoElement::Marker] {
            if let Some(Content::Url(src)) = styled.pseudo_style(id, side).map(|s| &s.content) {
                srcs.push(src.clone());
            }
        }
        // E215-M6
        if let Some(Content::Url(src)) = styled.get(id).map(|s| &s.content) {
            srcs.push(src.clone());
        }
        if doc.is_image(id) {
            // E15-M2: decode the SAME url the box tree will blit (resolve_img_src
            // is shared with boxtree.rs), so decode == blit even for responsive
            // <img>. A plain `<img src=x>` resolves to `x` — byte-identical.
            srcs.extend(starfish_layout::image_key(doc, id, vp).map(named)); // E145-M7
        }
        // E215-M3
        let embedded = starfish_layout::embedded_image(doc, id);
        let allowed = |src: &&str| images.resolve(src).is_some_and(|u| csp.allows_url("object-src", &u, None));
        srcs.extend(embedded.filter(allowed).map(str::to_string));
        // E15-M3: decode a `<video poster>` so the poster can be blitted.
        if doc.tag_name(id) == Some("video") {
            if let Some(poster) = doc.get_attribute(id, "poster") {
                srcs.push(poster.to_string());
            }
        }
        // E55-M1: decode an SVG `<image href>` (or `xlink:href`) so the inline-SVG
        // painter can blit its pixels (or render a parsed `*.svg`). The href is
        // keyed by its raw value like every other image src.
        // E100-M2: an `<feImage href>` too (not an `#id` element reference).
        if matches!(doc.tag_name(id), Some("image" | "feImage")) {
            if let Some(href) = doc
                .get_attribute(id, "href")
                .or_else(|| doc.get_attribute(id, "xlink:href"))
                .filter(|h| !h.starts_with('#'))
            {
                srcs.push(named(href.to_string()));
            }
        }
        for c in doc.children(id) {
            stack.push(c);
        }
    }
    // E102-M5: an image CSP `img-src` blocks stays undecoded (broken).
    srcs.retain(|s| {
        images
            .resolve(s)
            .is_some_and(|u| csp.allows_url("img-src", &u, None))
    });
    // E90-M7: fetch the not-yet-decoded images together, then decode in order.
    images.prefetch(&srcs);
    images.next_pass(); // E104-M3
    for src in &srcs {
        images.get(src);
    }
    // E143-M10: the canvases hold the images they show, no element has to.
    #[cfg(feature = "canvas")]
    for id in subtree(doc, doc.root()) {
        if let Some(ops) = doc.canvas_ops(id) {
            raster::load_canvas_images(ops, images);
        }
    }
    images.evict(image_store::IMAGE_CACHE_BYTES); // E104-M3
}

/// The `url(...)` images of a style's backgrounds (E16-M2), masks and border. `None`
/// style → empty.
fn bg_url_srcs(style: Option<&ComputedStyle>) -> impl Iterator<Item = String> + '_ {
    style
        .into_iter()
        .flat_map(|s| {
            let layers = s.background_layers.iter().chain(s.mask.iter().map(|m| &m.layer));
            let border = s.border_image.as_ref().and_then(|b| b.source.as_ref());
            let shape = match s.shape_outside.as_deref() {
                Some(starfish_style::ShapeOutside::Image(image)) => {
                    bg_image_url_srcs(&starfish_layout::shape_image(image)) // E212-M3
                }
                _ => Vec::new(),
            };
            layers.map(|l| &l.image).chain(border).flat_map(bg_image_url_srcs).chain(shape)
        })
}

/// E48-M3: the `url(...)` sources reachable from a `BgImage`, recursing into
/// `cross-fade()` operands so a faded `url` is still fetched.
fn bg_image_url_srcs(image: &BgImage) -> Vec<String> {
    match image {
        BgImage::Url(src) if src.is_empty() => Vec::new(),
        BgImage::Url(src) => vec![src.clone()],
        BgImage::CrossFade(parts) => parts.iter().flat_map(|(i, _)| bg_image_url_srcs(i)).collect(),
        _ => Vec::new(),
    }
}

/// End-to-end: HTML string → rendered RGBA pixmap, resolving and fetching the
/// document's external resources (linked CSS, images) against `base` through
/// `loader`. `base` is the document's own URL. The page height grows with
/// content; the pixmap is `round(viewport_width) × round(root margin-box
/// height)` (each at least 1).
pub fn render_document(
    html: &str,
    base: &Url,
    viewport_width: f32,
    loader: &dyn ResourceLoader,
) -> Pixmap {
    render_document_at(html, base, viewport_width, loader, 0.0)
}

/// Like [`render_document`], but samples CSS animations at clock `at_seconds`
/// (E17-M1). At `at_seconds == 0.0` with no `@keyframes` present, this is
/// byte-identical to the pre-animation render path (the animation pass is gated
/// off, leaving the StyledTree untouched).
pub fn render_document_at(
    html: &str,
    base: &Url,
    viewport_width: f32,
    loader: &dyn ResourceLoader,
    at_seconds: f32,
) -> Pixmap {
    render_document_at_prefs(
        html,
        base,
        viewport_width,
        loader,
        at_seconds,
        MediaPrefs::default(),
    )
}

/// Like [`render_document_at`], but with explicit `@media` user preferences
/// (E27-M2) — e.g. a dark color scheme or coarse pointer from CLI flags.
pub fn render_document_at_prefs(
    html: &str,
    base: &Url,
    viewport_width: f32,
    loader: &dyn ResourceLoader,
    at_seconds: f32,
    prefs: MediaPrefs,
) -> Pixmap {
    render_page_at_prefs(html, base, viewport_width, loader, at_seconds, prefs).0
}

/// A form submission: the URL to load and, for `method=post`, the request
/// body as (content type, bytes) (E85).
#[derive(Debug, Clone, PartialEq)]
pub struct Submission {
    pub url: Url,
    pub post: Option<(String, Vec<u8>)>,
    /// E143-M9: the document the form (or the link) is in.
    pub asker: Option<Asker>,
}

/// E157-M5: the place in the line above or below (`down`) the one `at` is in, as many
/// characters in it; `nl` tells what ends a line.
// shortcut: the lines of the text, not those it is wrapped into, and the column is
// forgotten on a short line; ask the layout when a long text is edited so.
fn line_off(chars: &[char], at: usize, down: bool, nl: impl Fn(&char) -> bool) -> Option<usize> {
    let start = |i: usize| chars[..i].iter().rposition(&nl).map_or(0, |i| i + 1);
    let from = start(at);
    let to = match down {
        true => at + chars[at..].iter().position(&nl)? + 1,
        false => start(from.checked_sub(1)?),
    };
    let len = chars[to..].iter().position(&nl).unwrap_or(chars.len() - to);
    Some(to + len.min(at - from))
}

/// Where [`Page::move_caret`] takes the caret (E84).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaretMove {
    /// One character back / forward.
    Left,
    Right,
    /// E193-M2: to the start / end of a word.
    WordLeft,
    WordRight,
    /// Start / end of the line.
    Home,
    End,
    /// E157-M5: a line up / down.
    Up,
    Down,
}

/// E193: where the word from the char `at` of `chars` on ends, or the one before it starts.
fn word_end(chars: &[char], at: usize, forward: bool) -> usize {
    let class = |i: usize| starfish_dom::editing::word_class(chars[i]);
    let mut way: Box<dyn Iterator<Item = usize>> = if forward { Box::new(at..chars.len()) } else { Box::new((0..at).rev()) };
    let after = |i: usize| if forward { i + 1 } else { i };
    let Some(first) = way.find(|&i| class(i) != 1) else { return if forward { chars.len() } else { 0 } };
    way.take_while(|&i| class(i) == class(first)).last().map_or(after(first), after)
}

/// E194: how deep shadow trees in one another are looked at for the focus.
const SCOPES: usize = 100;

/// What a window shell needs besides the pixels (E75-M2).
#[derive(Debug, Clone, Default)]
pub struct PageInfo {
    /// Text of the document's first `<title>`, whitespace-trimmed; `None` if
    /// absent/empty.
    pub title: Option<String>,
    /// Page-space border-box rects of `<a href>` elements with their resolved
    /// (absolute) URL. An inline link wrapping across lines yields one entry per
    /// line.
    pub links: Vec<(Rect, Url)>,
    /// E143-M9: the documents the links are in: each entry holds for the links
    /// from its index on.
    pub askers: Vec<(usize, Option<Asker>)>,
    /// True when the page has CSS animations or transitions (i.e. a later
    /// `at_seconds` may render differently).
    pub animated: bool,
    /// Fragment targets: (`id` — or `<a name>` — value, page-space top y), in
    /// layout order (E76-M1).
    pub anchors: Vec<(String, f32)>,
    /// Hit-test list: where every laid-out box is painted (its border box
    /// through ancestor transforms and scroll offsets, clipped by `overflow`
    /// ancestors) with its element, in paint order — the LAST entry
    /// containing a point is the topmost box under it (E77-M1, E82-M3).
    pub hit: Vec<(Rect, NodeId)>,
    /// E156-M3: where the shapes of an `<svg>` are, and how many of `hit` are painted
    /// before them: one that is hit ([`Page::shape_at`]) is over those.
    pub svgs: Vec<(usize, Rect, NodeId)>,
    /// Scroll containers (`overflow: auto|scroll` boxes whose content
    /// overflows): page-space padding box + element, innermost last (E82).
    pub scrollers: Vec<(Rect, NodeId)>,
    /// Where the text caret of the focused editable text control goes: a thin
    /// page-space rect at the end of its value (E83). `None` when the focused
    /// element is not a text control (or is not rendered).
    pub caret: Option<Rect>,
    /// E197-M1: how wide the page is: the window scrolls over that.
    pub width: f32,
}

impl PageInfo {
    /// E143-M9: the document the link `link` (one of `links`) is in.
    pub fn asker_of(&self, link: &Url) -> Option<Asker> {
        let at = self.links.iter().position(|(_, u)| std::ptr::eq(u, link))?;
        self.askers.iter().rfind(|(from, _)| *from <= at)?.1.clone()
    }
}

/// Where a box's layout coordinates land on the page: the accumulated
/// ancestor transform / scroll matrix (`None` = identity, which keeps rects
/// exact) and the page-space `overflow` clip (E82-M3).
#[derive(Clone, Copy, Default)]
struct Space {
    at: Place,
    clip: Option<Rect>,
}

impl Space {
    fn then(self, m: Map) -> Space {
        Space { at: self.at.moved(m), ..self }
    }

    /// Of what moves by (x, y) in it.
    fn moved(self, x: f32, y: f32) -> Space {
        self.then(Map::Flat([1.0, 0.0, 0.0, 1.0, x, y]))
    }

    /// The point in it that is at (x, y) on the page.
    fn back(self, (x, y): (f32, f32)) -> Option<(f32, f32)> {
        self.at.map().map_or(Some((x, y)), |m| m.back((x, y)).map(|p| p.0))
    }

    /// `r` as painted; `None` when it is clipped away.
    // shortcut: rotated/skewed boxes map to their bounding box, and rounded
    // overflow clips / `clip-path` are ignored; hit-test the shapes if needed.
    fn rect(self, r: Rect) -> Option<Rect> {
        let r = self.at.map().map_or(r, |m| m.seen(r));
        let Some(c) = self.clip else {
            return Some(r);
        };
        let (x, y) = (r.x.max(c.x), r.y.max(c.y));
        let width = (r.x + r.width).min(c.x + c.width) - x;
        let height = (r.y + r.height).min(c.y + c.height) - y;
        (width > 0.0 && height > 0.0).then_some(Rect { x, y, width, height })
    }

    /// The space `b` itself is painted in (its own `transform` applied).
    fn of(self, b: &LayoutBox, styled: &StyledTree, doc: &Document) -> Space {
        let flat = self.at.space.is_some() && in_inline(b, styled, doc);
        let from = if flat { Space { at: self.at.flat(), ..self } } else { self };
        from.opened(b, display::layer_transform(b, styled), styled)
    }

    /// The same when `b` is moved by `m`.
    fn opened(self, b: &LayoutBox, m: Option<Map>, styled: &StyledTree) -> Space {
        let mut to = m.map_or(self, |m| self.then(m));
        if let Some(r) = display::clip_rect_of(b, styled) {
            to.clip = Some(to.rect(r).unwrap_or_default());
        }
        to
    }

    /// Of what is inside of the `overflow` clip of `b`.
    fn entered(mut self, b: &LayoutBox, styled: &StyledTree) -> Space {
        if let Some((pad, _)) = display::clip_of(b, styled) {
            self.clip = Some(self.rect(pad).unwrap_or_default());
        }
        self
    }

    /// Of what `b` scrolls.
    fn scrolled(self, b: &LayoutBox, styled: &StyledTree, doc: &Document) -> Space {
        display::scroll_offset_of(b, styled, doc).map_or(self, |(x, y)| self.moved(-x, -y))
    }
}

/// Collects `PageInfo::hit` / `scrollers` in the order the boxes are painted in
/// (`order::walk`), with the same transform / clip / scroll helpers (E82-M3).
struct HitWalk<'a> {
    styled: &'a StyledTree,
    doc: &'a Document,
    fonts: &'a FontDb,
    hit: Vec<(Rect, NodeId)>,
    svgs: Vec<(usize, Rect, NodeId)>,
    scrollers: Vec<(Rect, NodeId)>,
    /// Scrollable range (max scrollLeft, max scrollTop) per scroller.
    range: HashMap<NodeId, [(f32, f32); 2]>,
    /// The focused element, and its form-control box once the walk meets it:
    /// (content box, the space it is painted in) — for `PageInfo::caret`.
    focus: Option<NodeId>,
    control: Option<(Rect, Space)>,
    /// E99-M5: `frames::hits` of the page, when it has frames.
    frames: Option<FrameHits<'a>>,
    /// Where the next box is painted, and what that was outside of each open one.
    sp: Space,
    outer: Vec<Space>,
}

/// E99-M5: (the `<iframe>` element, its content box and the space it is
/// painted in, the hit list, the SVGs, the scrollers).
type FrameHits<'a> = &'a dyn Fn(
    NodeId,
    (Rect, Space),
    &mut Vec<(Rect, NodeId)>,
    &mut Vec<(usize, Rect, NodeId)>,
    &mut Vec<(Rect, NodeId)>,
);

impl<'b> order::Visit<'b> for HitWalk<'_> {
    fn open(&mut self, b: &'b LayoutBox, m: Option<Map>) {
        self.outer.push(self.sp);
        self.sp = self.sp.opened(b, m, self.styled);
    }

    fn close(&mut self) {
        self.sp = self.outer.pop().unwrap_or_default();
    }

    fn enter(&mut self, b: &'b LayoutBox) {
        self.outer.push(self.sp);
        self.sp = self.sp.entered(b, self.styled).scrolled(b, self.styled, self.doc);
    }

    fn leave(&mut self) {
        self.close();
    }

    fn paint(&mut self, b: &'b LayoutBox) {
        let sp = self.sp;
        let node = b.style.node();
        let hidden = display::hidden(b, self.styled); // E83-M3
        if Some(node) == self.focus && matches!(b.kind(), BoxKind::FormControl) && !hidden {
            self.control = Some((b.dimensions.content, sp));
        }
        let inert = b.style(self.styled).is_some_and(|s| s.pointer_events == PointerEvents::None)
            || hidden
            || self.doc.is_inert(node); // E108-M5
        if let Some(r) = sp.rect(b.dimensions.border_box()).filter(|_| !inert) {
            self.hit.push((r, node));
            // E99-M5: then what the frame in an `<iframe>` box shows.
            if let (Some(frame), BoxKind::Embed) = (self.frames, b.kind()) {
                frame(node, (b.dimensions.content, sp), &mut self.hit, &mut self.svgs, &mut self.scrollers);
            }
        }
        // E156-M3: its shapes are hit also where it is not.
        if b.kind() == BoxKind::Svg && !self.doc.is_inert(node) {
            const FAR: f32 = 100_000.0;
            let c = b.dimensions.content;
            let out = Rect { x: c.x - FAR, y: c.y - FAR, width: 2.0 * FAR, height: 2.0 * FAR };
            let area = if b.overflow(self.styled).visible() { out } else { c };
            self.svgs.extend(sp.rect(area).map(|r| (self.hit.len(), r, node)));
        }
        // E156-M2: the space between the parts of an inline element.
        if b.kind() == BoxKind::LineBox {
            let measurer = &font::FontMeasurer(self.fonts);
            let area = starfish_layout::Dimensions::border_box;
            let rects = starfish_layout::Rects { doc: self.doc, styled: self.styled, measurer, area, seen: false };
            for (n, r) in rects.inlines(b) {
                let style = self.styled.get(n);
                let taken = style.is_some_and(|s| {
                    s.pointer_events != PointerEvents::None && s.visibility == starfish_style::Visibility::Visible
                });
                if taken && !b.ellipsis_hidden && !self.doc.is_inert(n) {
                    self.hit.extend(sp.rect(r).map(|r| (r, n)));
                }
            }
        }
        // Element boxes only: line / anonymous boxes borrow their container's style.
        if matches!(b.kind(), BoxKind::BlockContainer | BoxKind::InlineBlock) {
            if let Some((pad, [x, y])) = display::scroll_geometry(b, self.styled) {
                // E108-M8: not the way that is `hidden`.
                let o = b.overflow(self.styled);
                let open = |o, range| if o == starfish_style::Overflow::Hidden { (0.0, 0.0) } else { range };
                let range = [open(o.x, x), open(o.y, y)];
                if range != [(0.0, 0.0); 2] {
                    self.range.insert(node, range);
                    self.scrollers.extend(sp.rect(pad).map(|r| (r, node)));
                }
            }
        }
    }
}

#[cfg(feature = "js")]
fn fonts_of(measurer: &dyn starfish_layout::TextMeasurer) -> Option<&FontDb> {
    measurer.as_any()?.downcast_ref()
}

/// Tree pre-order of `root`'s subtree (`root` included).
fn subtree(doc: &Document, root: NodeId) -> Vec<NodeId> {
    let (mut out, mut stack) = (Vec::new(), vec![root]);
    while let Some(n) = stack.pop() {
        out.push(n);
        stack.extend(doc.children(n).into_iter().rev());
    }
    out
}

/// `Some(is_radio)` for an `<input type=checkbox|radio>`.
fn choice_input(doc: &Document, n: NodeId) -> Option<bool> {
    let ty = doc.get_attribute(n, "type").filter(|_| doc.tag_name(n) == Some("input"))?;
    if ty.eq_ignore_ascii_case("radio") {
        Some(true)
    } else {
        ty.eq_ignore_ascii_case("checkbox").then_some(false)
    }
}

/// [`Page::activate`] on the document: the checkedness of the control state
/// (E114-M1) — what layout, `:checked` and `FormData` all read. Checking a
/// radio unchecks its group (`Document::set_checkedness`).
// shortcut: `<fieldset disabled>` is not honoured; add it when a page relies on it.
fn activate_default(doc: &mut Document, node: NodeId) {
    let Some(target) = activation_target(doc, node) else {
        return;
    };
    let radio = choice_input(doc, target) == Some(true);
    let checked = doc.checkedness(target);
    // E114-M5: a click settles a checkbox's `indeterminate`.
    // shortcut: a cancelled click does not bring it back (`undo_activation`).
    if !radio {
        doc.set_indeterminate(target, false);
    }
    if !(radio && checked) {
        doc.set_checkedness(target, !checked);
    }
}

fn takes_click(doc: &Document, n: NodeId) -> bool {
    matches!(doc.tag_name(n), Some("label" | "input" | "button" | "select" | "textarea" | "a"))
}

/// E153-M3: the control of the `<label>` that `node` is in. The nearest interactive
/// element takes a click: a link or a button inside a label is not its control.
fn labeled(doc: &Document, node: NodeId) -> Option<NodeId> {
    let up = |n| std::iter::successors(Some(n), |&n| doc.parent(n));
    let label = up(node).find(|&n| takes_click(doc, n))?;
    if doc.tag_name(label) != Some("label") {
        return None;
    }
    let is_control =
        |n: &NodeId| matches!(doc.tag_name(*n), Some("input" | "textarea" | "select" | "button")) || doc.is_form_custom(*n);
    let control = match doc.get_attribute(label, "for") {
        Some(id) => {
            let root = up(label).find(|&n| doc.shadow_mode(n).is_some());
            let mut tree = subtree(doc, root.unwrap_or(doc.root())).into_iter();
            tree.find(|&n| doc.get_attribute(n, "id") == Some(id)).filter(is_control)
        }
        None => subtree(doc, label).into_iter().find(is_control),
    }?;
    doc.get_attribute(control, "disabled").is_none().then_some(control)
}

/// The enabled checkbox / radio a click on `node` acts on, after resolving the
/// nearest interactive ancestor and a `<label>` to its control.
fn activation_target(doc: &Document, node: NodeId) -> Option<NodeId> {
    let up = |n| std::iter::successors(Some(n), |&n| doc.parent(n));
    let target = match labeled(doc, node) {
        Some(control) => control,
        None => up(node).find(|&n| takes_click(doc, n))?,
    };
    choice_input(doc, target)?;
    doc.get_attribute(target, "disabled").is_none().then_some(target)
}

/// The value of the editable text control `n` — an `<input>` of a text-like
/// type or a `<textarea>`, its control state (E114-M1), as layout shows it;
/// `None` when `n` is not one or is `disabled` / `readonly`.
fn text_value(doc: &Document, n: NodeId) -> Option<String> {
    let attr = |a| doc.get_attribute(n, a);
    if attr("disabled").is_some() || attr("readonly").is_some() {
        return None;
    }
    match doc.tag_name(n)? {
        "textarea" => Some(starfish_layout::textarea_value(doc, n)),
        "input" => {
            let ty = attr("type").unwrap_or("").trim().to_ascii_lowercase();
            let text_like = matches!(
                ty.as_str(),
                "" | "text" | "search" | "url" | "tel" | "email" | "password" | "number"
            );
            text_like.then(|| doc.control_value(n))
        }
        _ => None,
    }
}

/// The selection of text control `n` (value `value`), in chars: (start, end,
/// the caret — the end that moves). E101-M3: it is the document's
/// (`Document::text_selection`, which scripts see too), clamped to the
/// value; a control without one has its caret at the start (HTML's initial value).
pub(crate) fn sel_at(doc: &Document, n: NodeId, value: &str) -> (usize, usize, usize) {
    let Some(s) = doc.text_selection(n) else {
        return (0, 0, 0);
    };
    let (a, b) = (utf16_to_char(value, s.start), utf16_to_char(value, s.end));
    (a, b, if s.backward == Some(true) { a } else { b })
}

/// E101-M3: select the chars from `anchor` to `focus` (the caret; equal: a
/// caret alone) of text control `n`, whose value is `value`.
fn set_sel(doc: &mut Document, n: NodeId, value: &str, anchor: usize, focus: usize) {
    let (a, f) = (char_to_utf16(value, anchor), char_to_utf16(value, focus));
    let backward = (a != f).then_some(f < a);
    let sel = starfish_dom::TextSelection { start: a.min(f), end: a.max(f), backward };
    doc.set_text_selection(n, sel);
}

/// The byte index of char offset `at` in `s`.
fn byte_at(s: &str, at: usize) -> usize {
    s.char_indices().nth(at).map_or(s.len(), |(i, _)| i)
}

/// The value of text control `n` as painted, per caret line (the char offset
/// the line starts at, its text): an input's (password-masked) value is one
/// line; a textarea's breaks like `display::emit_text_control` paints it, in
/// a content box `width` wide, one layout row (1.2em) apart.
fn caret_lines(
    doc: &Document,
    n: NodeId,
    value: &str,
    width: f32,
    measure: &dyn Fn(&str) -> f32,
) -> Vec<(usize, String)> {
    if doc.tag_name(n) == Some("textarea") {
        let chars: Vec<char> = value.chars().collect();
        return starfish_layout::textarea_lines(value, width, measure)
            .into_iter()
            .map(|r| (r.start, chars[r].iter().collect()))
            .collect();
    }
    if value.is_empty() {
        return vec![(0, String::new())]; // not the placeholder `input_display` would return
    }
    let kind = form_control_kind(doc, n);
    let password = matches!(kind, Some(FormControl::TextInput { password: true, .. }));
    vec![(0, input_display(doc, n, password).0)]
}

/// The font a text control's value is measured (and painted) with.
fn caret_font(style: &ComputedStyle) -> FontQuery<'_> {
    FontQuery {
        family: &style.font_family,
        style: style.font_style,
        weight: style.font_weight,
        size: style.font_size,
        letter_spacing: style.letter_spacing,
        word_spacing: style.word_spacing,
        features: style.font_features(),
        kerning: style.font_kerning,
        variations: style.font_variations(),
    }
}

/// [`PageInfo::caret`] for the editable text control `n`, whose content box
/// `cb` is painted in `sp`: a 1px rect at the caret offset (`sel_at`),
/// measured and placed like `display::emit_text_control` paints the value.
// shortcut: the caret stays inside the content box (the value is not scrolled
// to it) and `direction: rtl` is laid out as LTR; revisit with value scrolling
// / bidi controls.
fn caret_rect(
    doc: &Document,
    style: &ComputedStyle,
    fonts: &FontDb,
    n: NodeId,
    cb: Rect,
    sp: Space,
) -> Option<Rect> {
    let value = text_value(doc, n)?;
    let q = caret_font(style);
    let lm = fonts.line_metrics(&q);
    let height = lm.ascent + lm.descent;
    let measure = |s: &str| fonts.advance_width(s, &q);
    let lines = caret_lines(doc, n, &value, cb.width, &measure);
    // The last line starting at or before the caret (a caret at a soft wrap
    // shows at the start of the lower line).
    let at = sel_at(doc, n, &value).2; // E101-M3
    let row = lines.iter().rposition(|l| l.0 <= at).unwrap_or(0);
    let col = at - lines[row].0;
    let y = if doc.tag_name(n) == Some("textarea") {
        let row_h = display::control_row_height(style, fonts);
        cb.y + row as f32 * row_h + (row_h - height) / 2.0
    } else {
        cb.y + (cb.height - height) / 2.0
    };
    if y >= cb.y + cb.height {
        return None; // below the control's own content clip
    }
    let before: String = lines[row].1.chars().take(col).collect();
    let line_x = display::control_line_x(doc, n, style, cb.width, &lines[row].1, &measure);
    let x = (cb.x + line_x + measure(&before)).min(cb.x + cb.width);
    sp.rect(Rect { x, y, width: 1.0, height })
}

/// E114-M4: `typed` as a number input takes it in place of chars `start..end`
/// of `value`: a sign only at the start (`-`) or after an exponent's `e`,
/// and not before another sign (Chrome).
fn number_signs(value: &str, start: usize, end: usize, typed: &str) -> String {
    let mut prev = start.checked_sub(1).and_then(|i| value.chars().nth(i));
    let next = value.chars().nth(end);
    let mut kept = String::new();
    for c in typed.chars() {
        let sign = matches!(c, '+' | '-');
        let place = match prev {
            None => c == '-',
            Some(p) => matches!(p, 'e' | 'E'),
        };
        if !sign || place && !matches!(next, Some('+' | '-')) {
            kept.push(c);
            prev = Some(c);
        }
    }
    kept
}

/// Store `value` where [`text_value`] reads it: the dirty value (E114-M1).
fn set_text_value(doc: &mut Document, n: NodeId, value: &str) {
    doc.type_value(n, value);
}

/// [`Page::form_request`] on the document.
fn form_submission(
    doc: &Document,
    base: &Url,
    node: NodeId,
    asker: Option<Asker>,
) -> Option<Submission> {
    let asked = starfish_layout::form_request(doc, node)?; // E143-M3
    let action = base.join(&asked.action).ok()?;
    let entries = &asked.entries;
    let (url, post) = starfish_net::submission(action, asked.post, asked.enctype, entries);
    Some(Submission { url, post, asker })
}

/// Collect fragment targets: the top of the first box of every element with an
/// `id` (or an `<a name>`).
fn collect_anchors(
    b: &LayoutBox,
    doc: &Document,
    seen: &mut std::collections::HashSet<NodeId>,
    out: &mut Vec<(String, f32)>,
) {
    let id = b.style.node();
    if seen.insert(id) {
        let name = doc.get_attribute(id, "id").or_else(|| {
            (doc.tag_name(id) == Some("a"))
                .then(|| doc.get_attribute(id, "name"))
                .flatten()
        });
        if let Some(name) = name.filter(|n| !n.is_empty()) {
            out.push((name.to_string(), b.dimensions.border_box().y));
        }
    }
    for c in &b.children {
        collect_anchors(c, doc, seen, out);
    }
}

/// Text of the first `<title>` in document order, trimmed; `None` if empty.
fn document_title(doc: &Document) -> Option<String> {
    let mut stack = vec![doc.root()];
    while let Some(id) = stack.pop() {
        if doc.tag_name(id) == Some("title") {
            let mut text = String::new();
            for c in doc.children(id) {
                if let NodeKind::Text(t) = doc.kind(c) {
                    text.push_str(t);
                }
            }
            let text = text.trim();
            return (!text.is_empty()).then(|| text.to_string());
        }
        for c in doc.children(id).into_iter().rev() {
            stack.push(c);
        }
    }
    None
}

/// Collect link rects from the laid-out tree. A box belongs to a link when its
/// node or an ancestor is an `<a href>`; its subtree is then not descended.
/// Inline link text is laid out as per-word fragments, so consecutive fragments
/// of the same `<a>` on the same line are merged into one rect.
fn collect_links(root: &LayoutBox, styled: &StyledTree, doc: &Document, base: &Url, out: &mut Vec<(Rect, Url)>) {
    // The anchor of the previous fragment.
    let mut last = None;
    order::each(root, styled, doc, &mut |b, sp| {
        let is_link = |&id: &NodeId| doc.tag_name(id) == Some("a") && doc.get_attribute(id, "href").is_some();
        let anchor = std::iter::successors(Some(b.style.node()), |&id| doc.parent(id)).find(is_link);
        // E83-M3: a hidden box is no link target; its visible descendants still are.
        // E108-M5: nor an inert one.
        let Some(a) = anchor.filter(|&a| !display::hidden(b, styled) && !doc.is_inert(a)) else {
            return true;
        };
        let url = doc.get_attribute(a, "href").and_then(|h| base.join(h).ok());
        // None: a bad URL, or clipped away.
        let (Some(url), Some(r)) = (url, sp.rect(b.dimensions.border_box())) else {
            return false;
        };
        match out.last_mut() {
            Some((p, _)) if last == Some(a) && p.y == r.y && p.height == r.height => {
                let right = (p.x + p.width).max(r.x + r.width);
                p.x = p.x.min(r.x);
                p.width = right - p.x;
            }
            _ => out.push((r, url)),
        }
        last = Some(a);
        false
    });
}

/// Like [`render_document_at_prefs`], but also returns the [`PageInfo`] a window
/// shell needs (title, link rects, whether the page animates) (E75-M2).
pub fn render_page_at_prefs(
    html: &str,
    base: &Url,
    viewport_width: f32,
    loader: &dyn ResourceLoader,
    at_seconds: f32,
    prefs: MediaPrefs,
) -> (Pixmap, PageInfo) {
    Page::load(html, base, viewport_width, loader, prefs).render(viewport_width, at_seconds)
}

/// A loaded document: the width-independent work done once (E76-M2).
pub struct Page<'a> {
    /// Post-script DOM.
    doc: Document,
    /// Pre-script DOM: the `from` side of CSS transitions.
    pre_doc: Document,
    author: Vec<Stylesheet>,
    fonts: std::rc::Rc<FontDb>, // E105-M3c: shared with the scripts
    base: Url,
    /// Owned or borrowed (`&L` is a loader too): an owning page is `'static`,
    /// so a window shell can keep it without a self-referential struct (E76-M4).
    loader: std::rc::Rc<dyn ResourceLoader + 'a>, // E99-M1: shared with child frames
    prefs: MediaPrefs,
    /// Images decoded by earlier renders (E77-M4); `render` is `&self`.
    images: std::cell::RefCell<image_store::ImageCache>,
    /// Some author rule uses `:hover`/`:active`/`:focus*`/`:target` (E77-M5).
    dynamic: bool,
    /// The live script context of a [`Page::load_live`] page (E78-M3).
    session: Option<starfish_js::ScriptSession>,
    /// E100-M4: the script animations of a page without a live context.
    animations: starfish_js::ScriptAnimations,
    /// Scrollable range per scroll container, from the last `render` (E82-M3).
    scroll_range: std::cell::RefCell<HashMap<NodeId, [(f32, f32); 2]>>,
    // E101-M3: the caret (E84-M2) is the document's `text_selection`.
    /// The focused form control in the last `render`: its content box, the
    /// space it is painted in and its style — for `place_caret` (E84-M2).
    caret_box: std::cell::RefCell<Option<(NodeId, Rect, Space, ComputedStyle)>>,
    /// E181-M1: the element the user drags selected text of.
    dragged: Option<NodeId>,
    /// E149-M5: whether the colour scheme of the root is dark, and that of the
    /// `<iframe>` this page is in.
    dark: (std::cell::Cell<bool>, std::cell::Cell<bool>),
    /// E92-M4: the last frame and what it was rendered from — see `render`.
    /// Cleared by `sync`, the only place the render DOM / sheets change
    /// (besides the interaction state, which reaches the frame via its styles).
    frame: std::cell::RefCell<Option<Frame>>,
    /// E103-M1: the frame `sync` retired and what changed since — see `Stale`.
    stale: std::cell::RefCell<Option<Stale>>,
    /// E103-M2: what `author` was collected from; `sync` collects again only
    /// when it differs.
    sheet_sources: mutation::SheetSources,
    /// E103-M2: the last `styles` sampled a script / SMIL effect into its
    /// tree (which `restyle_mutation` does not sample again).
    overridden: std::cell::Cell<bool>,
    /// E92-M4: renders that ran layout + paint (tests count reuses with it).
    full_renders: std::cell::Cell<usize>,
    /// E94-M5: the pre-script (transition `from`) styles at a viewport width:
    /// `pre_doc` never changes and `sync` (the only place `author` changes)
    /// clears it.
    from_styles: std::cell::RefCell<Option<(f32, std::rc::Rc<StyledTree>)>>,
    /// E108-M3: `ScriptSession::frames_since` of `snapshots`.
    frames_seen: u64,
    /// E108-M3: the last styles with something animated in them, before it
    /// was sampled, and what they were made from besides `author` and
    /// `prefs`: the width, the document's version and interaction state.
    base_styles: std::cell::RefCell<Option<((f32, u64, Interaction), StyledTree)>>,
    /// E96-M3: the last render's display list and pixmap size, for
    /// `raster_rows`.
    list: std::cell::RefCell<Option<(Vec<PaintCmd>, u32, u32)>>,
    /// E100-M3: the last SMIL sample — see `smil`.
    smil: std::cell::RefCell<Option<(u64, f32, Option<std::rc::Rc<SmilFrame>>)>>,
    /// E99-M1: the nested document of each `<iframe>` element, loaded for the
    /// content box the last layout gave it (E99-M2 fills it).
    children: std::cell::RefCell<HashMap<NodeId, frames::ChildFrame<'a>>>,
    /// E99-M2: the URLs of the documents this one is nested in, outermost
    /// first, then its own (a top-level page: its own alone).
    chain: Vec<Url>,
    /// E99-M2: the frames the script side loaded, built into `children`
    /// instead of loaded again (`frames::resync` refreshes a live page's).
    snapshots: Vec<starfish_js::FrameSnapshot>,
    /// E99-M2: a live page's loader, so its child frames are live too.
    live: Option<std::rc::Rc<dyn ResourceLoader>>,
    /// E99-M5: for a frame the script side owns (`FrameSnapshot::live`): the
    /// document its realm holds, which default actions write to as a live
    /// page's write to its session's — and the `mutation_version` of it
    /// that `doc` is a copy of.
    remote: Option<std::rc::Rc<std::cell::RefCell<Document>>>,
    seen: u64,
    /// E152-M3: `FontDb::changes` as the last frame had them.
    fonts_seen: std::cell::Cell<u64>,
    /// E143-M9: such a frame's `FrameSnapshot::asker`.
    framed_as: Option<Asker>,
    /// E99-M5: the names of the child frames' nodes (`frames::Handles`).
    handles: std::cell::RefCell<frames::Handles>,
    /// E101-M2: the last render's layout, for `position_at` / `position_rect`.
    geometry: std::cell::RefCell<Option<selection::Geometry>>,
    /// E103-M5: the rest of the last frame a paint-only frame builds on.
    kept: std::cell::RefCell<paint_only::Kept>,
    /// E225-M2: how far the window was scrolled at the last `set_view`.
    view_scroll: std::cell::Cell<(f32, f32)>,
    /// E108-M8: how far down the window shows the page.
    scroll: f32,
    /// E197-M1: and how far to the right: what is painted starts there.
    left: std::cell::Cell<f32>,
    /// E114-M4: the radio an arrow key moved to, for the shell to focus
    /// (`take_requests`).
    focus_request: Option<NodeId>,
}

/// E100-M3: the SMIL animations of a frame: the values sampled at its clock
/// and the document with them applied, which the frame styles, lays out and
/// paints instead of `Page::doc` (`None`: nothing is animated right now).
struct SmilFrame {
    values: Vec<smil::Sampled>,
    doc: Option<Document>,
}

/// E103-M1: the last frame of a document that changed since (`sync`), for
/// the next render to start from instead of from nothing: its styles (and,
/// in `Page::geometry`, its layout) with the nodes that differ now.
struct Stale {
    frame: Frame,
    /// `Document::changed_since` the frame's document, over every `sync`
    /// since the frame.
    nodes: Vec<NodeId>,
    /// The author sheets may differ from the frame's: a changed node is (in)
    /// a `<style>` or a `<link>`. Nothing of the frame can be trusted then.
    sheets: bool,
    /// E103-M2: each of `nodes` as it was in the frame's document (`None`:
    /// created since) — what `restyle_mutation` reads the change from.
    was: HashMap<NodeId, Option<starfish_dom::Node>>,
    /// E103-M2: `restyle_mutation` made this render's styles from the
    /// frame's: the damage it found, in place of `damage_since` (the frame's
    /// tree moved into the render — `frame.styled` is empty then).
    damage: Option<Vec<(NodeId, starfish_style::RestyleDamage)>>,
    /// E103-M6: the same changes as a paint-only frame asks about them.
    paint: Option<paint_only::Damage>,
}

impl Stale {
    /// E103-M2: the frame, nothing changed yet.
    fn of(frame: Frame) -> Stale {
        Stale { frame, nodes: Vec::new(), sheets: false, was: HashMap::new(), damage: None, paint: None }
    }
}

/// E92-M4: a rendered frame with its inputs that are not in the DOM.
struct Frame {
    /// E103-M1: `styled` is the tree from before a container-query restyle,
    /// which the frame's layout was not made from.
    containers: bool,
    width: f32,
    /// E95-M2: the whole interaction state (was the focus alone).
    interaction: Interaction,
    /// The styles layout started from (before any container-query restyle).
    styled: StyledTree,
    /// E95-M2: the clock `styled` was sampled at, and whether nothing in it
    /// animates (so it holds at any clock) — for `restyle_interaction`.
    at_seconds: f32,
    is_static: bool,
    /// E95-M2: the document's `mutation_version` the frame matches;
    /// `set_interaction` carries it over its own bump.
    version: u64,
    /// E100-M3: the SMIL sample the frame was rendered with.
    smil: Option<std::rc::Rc<SmilFrame>>,
    /// E139-M24: `ScriptSession::animation_changes` then.
    changes: u64,
}

impl<'a> Page<'a> {
    /// Parse, run scripts (against `viewport_width`), collect author sheets,
    /// load `@font-face` faces.
    pub fn load(
        html: &str,
        base: &Url,
        viewport_width: f32,
        loader: impl ResourceLoader + 'a,
        prefs: MediaPrefs,
    ) -> Page<'a> {
        Self::load_encoded(html, "UTF-8", &[], base, viewport_width, loader, prefs)
    }

    /// E98-M2: [`Page::load`] for a document decoded from `encoding`
    /// (`starfish_net::decode_html`): `document.characterSet` and the
    /// fallback encoding of its sheets and scripts. E102-M5: `headers` are
    /// the document response's (`Content-Security-Policy`).
    pub fn load_encoded(
        html: &str,
        encoding: &'static str,
        headers: &[(String, String)],
        base: &Url,
        viewport_width: f32,
        loader: impl ResourceLoader + 'a,
        prefs: MediaPrefs,
    ) -> Page<'a> {
        let boxed = std::rc::Rc::new(loader);
        let doc = (encoding, headers);
        Self::load_with(html, doc, base, viewport_width, boxed, None, prefs, (&[], None, None))
    }

    /// Like [`Page::load`], but the script context stays alive, so
    /// [`Page::dispatch_event`] reaches the page's event handlers (E78-M3),
    /// and in real time: timers with a delay wait for [`Page::advance`]
    /// instead of draining at load (E79-M5).
    pub fn load_live(
        html: &str,
        base: &Url,
        viewport_width: f32,
        loader: std::rc::Rc<dyn ResourceLoader>,
        prefs: MediaPrefs,
    ) -> Page<'static> {
        Page::load_live_encoded(html, "UTF-8", &[], base, viewport_width, loader, prefs)
    }

    /// E98-M2: [`Page::load_live`] for a document decoded from `encoding`
    /// (E102-M5: with the response `headers`, as [`Page::load_encoded`]).
    pub fn load_live_encoded(
        html: &str,
        encoding: &'static str,
        headers: &[(String, String)],
        base: &Url,
        viewport_width: f32,
        loader: std::rc::Rc<dyn ResourceLoader>,
        prefs: MediaPrefs,
    ) -> Page<'static> {
        let boxed = loader.clone();
        Page::load_with(
            html,
            (encoding, headers),
            base,
            viewport_width,
            boxed,
            Some(loader),
            prefs,
            (&[], None, None),
        )
    }

    /// E99-M2: `frame` is (the URLs of the documents this one is nested in,
    /// the base URL an `about:` frame document takes from its parent).
    #[allow(clippy::too_many_arguments)]
    fn load_with(
        html: &str,
        (encoding, headers): (&'static str, &[(String, String)]),
        url: &Url,
        viewport_width: f32,
        boxed: std::rc::Rc<dyn ResourceLoader + 'a>,
        live: Option<std::rc::Rc<dyn ResourceLoader>>,
        prefs: MediaPrefs,
        (ancestors, about_base, container): (&[Url], Option<&Url>, Option<(&Document, NodeId)>),
    ) -> Page<'a> {
        let loader: &dyn ResourceLoader = &*boxed;
        // E198-M2: by the type the response said, else by the extension.
        let said = headers.iter().find(|(n, _)| n.eq_ignore_ascii_case("content-type"));
        let ty = starfish_net::document_type(said.map(|(_, v)| v.as_str()), url);
        let mut doc = starfish_html::parse_as(&ty, html, match cfg!(feature = "js") {
            true => starfish_html::parse,
            false => starfish_html::parse_without_scripts, // E151-M13
        });
        doc.set_referrer_policy(starfish_net::fetch::header_policy(headers).unwrap_or_default());
        doc.set_encoding(encoding); // E98-M2
        if let Some((parent, el)) = container {
            doc.set_frame_margins(parent, el); // E130-M1
        }
        // E143-M9: an `about:` frame has the policies of the document it is in.
        let parent = container.and_then(|(parent, _)| parent.csp());
        let from = parent.filter(|_| url.scheme() == "about");
        // E145-M7: and is that document's, which may have come over https.
        let around = container.map(|(parent, _)| parent);
        let own = around.filter(|_| url.scheme() == "about").and_then(|p| p.own_url());
        let own = own.and_then(|own| Url::parse(own).ok());
        doc.set_in_secure(around.is_some_and(|p| client_of(p, url).secure));
        let inherited = from.map_or(&[][..], |(_, policies)| policies);
        apply_csp(&mut doc, own.as_ref().unwrap_or(url), headers, inherited); // E102-M5

        // E90-M7: `<base href>` is the base for resources, links and forms;
        // scripts (so `location`) keep the document URL `url`. Then fetch the
        // document's sheets, scripts and images together before the sequential
        // passes below read them.
        // shortcut: a `<base>` inserted by a script is ignored; re-derive the
        // base after scripts if a page relies on it.
        let base = &document_base(&doc, about_base.unwrap_or(url));
        let vp = Viewport::new(viewport_width, prefs);
        prefetch_subresources(&doc, base, vp, loader);

        // E17-M3: snapshot the pre-script DOM so CSS transitions have a `from` style
        // to sample against. The clone is unconditional but cheap and doesn't affect
        // output; the transition pass itself is gated in `render`.
        let pre_doc = doc.clone();

        // E8-M1: collect author sheets BEFORE scripts so `getComputedStyle` can
        // cascade on demand during scripting. Threaded into `run_scripts`.
        let pre_sheets = std::rc::Rc::new(collect_author_sheets(&doc, base, loader));

        // E4-M1/M2: run <script>s against the (mutable) document BEFORE styling, so
        // styling sees the post-script DOM.
        #[cfg(all(feature = "js", feature = "canvas"))] // E104-M5
        starfish_js::set_canvas_rasterizer(raster::rasterize_canvas, || std::rc::Rc::new(FontDb::new())); // E100-M5
        // E105-M3c: scripts measure text with the page's fonts.
        let fonts = std::rc::Rc::new(FontDb::new());
        set_font_faces(&fonts, &pre_sheets, base);
        #[cfg(feature = "js")]
        starfish_js::set_text_measurer(fonts.clone());
        #[cfg(feature = "js")] // E108-M3: and see the sheets they add
        starfish_js::set_sheet_collector(starfish_js::SheetCollector {
            sources: |doc| {
                let mut h = std::hash::DefaultHasher::new();
                std::hash::Hash::hash(&format!("{:?}", mutation::sheet_sources(doc)), &mut h);
                std::hash::Hasher::finish(&h)
            },
            collect: collect_author_sheets,
        });
        #[cfg(feature = "js")] // E108-M1: and the images that load
        starfish_js::set_image_sizer(image_store::size);
        #[cfg(feature = "js")] // E117-M3: and what SMIL animates
        starfish_js::set_smil_sampler(|doc, t| {
            let values = smil::sample(doc, t).unwrap_or_default();
            let applied = (!values.is_empty()).then(|| {
                let mut doc = doc.clone();
                smil::apply(&mut doc, &values);
                doc
            });
            let values = values.into_iter().map(|s| (s.target, s.name, s.value));
            (values.collect(), applied)
        });
        #[cfg(feature = "js")] // E117-M4: and the SMIL timing
        starfish_js::set_smil_timeline(starfish_js::SmilTimeline {
            intervals: smil::intervals,
            events: smil::events,
        });
        #[cfg(feature = "js")] // E156-M2: and what is over what
        starfish_js::set_painting(starfish_js::Painting {
            within: display::within_corners,
            capture: |(root, styled, doc), measurer, (base, loader), vp, of| {
                let Some(fonts) = fonts_of(measurer) else { return vec![None; of.len()] };
                let guard = guarded(doc, base, loader, "img-src");
                let mut images = ImageStore::new(base.clone(), &guard);
                decode_images(doc, styled, vp, &mut images);
                let window = (vp.width, vp.height);
                let canvas = starfish_layout::page_extent(root, styled, doc, window);
                let page = display::Painter { styled, fonts, images: &images, doc, window, page: root, canvas, picture: None, out: &mut Vec::new(), ends: Vec::new() };
                of.iter().map(|n| transition::capture(&page, *n)).collect()
            },
            order: order::of,
            shapes_at: |doc, styled, measurer, svg, content, at| match fonts_of(measurer) {
                Some(fonts) => svg_hit::shapes_at(doc, styled, fonts, svg, content, at),
                None => Vec::new(),
            },
            text_box: |doc, styled, measurer, id| {
                display::svg_text_extent(doc, styled, fonts_of(measurer)?, id)
            },
        });
        #[cfg(feature = "js")] // E117-M4: and the geometry of shapes
        starfish_js::set_svg_geometry(starfish_js::SvgGeometry {
            bbox: smil::shape_bbox,
            length: |doc, styled, id| Some(smil::outline(doc, styled, id)?.length()),
            point_at: |doc, styled, id, d| {
                let path = smil::outline(doc, styled, id)?;
                let len = path.length();
                Some(path.at(if len > 0.0 { d / len } else { 0.0 }).0)
            },
        });
        let loaded = Some(fonts);
        let live_loader = live.clone(); // E99-M2
        #[cfg(not(feature = "js"))] // E104-M5: no script runs
        let (session, js) = {
            let _ = (live, pre_sheets, &mut doc);
            (None::<starfish_js::ScriptSession>, starfish_js::ScriptOutcome::default())
        };
        #[cfg(feature = "js")]
        let (session, js) = match live {
            Some(rc) => {
                let taken = std::mem::take(&mut doc);
                let (s, js) =
                    starfish_js::ScriptSession::start_realtime(taken, url, rc, pre_sheets, vp);
                doc = s.document().clone();
                (Some(s), js)
            }
            None => {
                let js =
                    starfish_js::run_scripts(&mut doc, url, loader, pre_sheets, vp);
                (None, js)
            }
        };
        report_console(&js.console, &js.errors, !ancestors.is_empty());
        let animations = js.animations; // E100-M4
        let (left, scroll) = js.scroll; // E108-M6

        // E99-M2: the frames the scripts loaded.
        let frames = session.as_ref().map_or(js.frames, |s| s.frames());
        let chain = (ancestors, url.clone());
        let (base, none) = (base.clone(), Document::default());
        let page = Self::from_document(doc, none, loaded, chain, base, frames, boxed, prefs);
        #[cfg(feature = "js")]
        let session = session.map(|mut s| {
            s.set_text_measurer(page.fonts.clone());
            s
        });
        Page { pre_doc, session, animations, live: live_loader, left: left.into(), scroll, ..page }
    }

    /// E99-M2: a page from a document whose scripts already ran (the tail of
    /// `load_with`; a frame the script side loaded starts here): its sheets
    /// are collected, nothing is parsed or executed. `chain` is (the URLs of
    /// the documents it is nested in, its own); `loaded` the fonts its scripts
    /// measured with.
    #[allow(clippy::too_many_arguments)]
    fn from_document(
        doc: Document,
        pre_doc: Document,
        loaded: Option<std::rc::Rc<FontDb>>,
        (ancestors, url): (&[Url], Url),
        base: Url,
        snapshots: Vec<starfish_js::FrameSnapshot>,
        boxed: std::rc::Rc<dyn ResourceLoader + 'a>,
        prefs: MediaPrefs,
    ) -> Page<'a> {
        let loader: &dyn ResourceLoader = &*boxed;
        // E8-M1: re-collect author sheets AFTER scripts — a script may have injected
        // a <style>/<link> (via innerHTML/insertAdjacentHTML) that must affect the
        // final render. For a no-script page this is an identical second walk.
        let author = collect_author_sheets(&doc, &base, loader);
        let sheet_sources = mutation::sheet_sources(&doc); // E103-M2
        let fonts = loaded.unwrap_or_else(|| std::rc::Rc::new(FontDb::new()));
        set_font_faces(&fonts, &author, &base);

        let dynamic = uses_interaction_state(&author);

        Page {
            doc,
            pre_doc,
            author,
            fonts,
            base,
            loader: boxed,
            prefs,
            images: Default::default(),
            dynamic,
            session: None,
            animations: Default::default(),
            scroll_range: Default::default(),
            caret_box: Default::default(),
            dragged: None,
            dark: Default::default(),
            frame: Default::default(),
            stale: Default::default(), // E103-M1
            sheet_sources,             // E103-M2
            overridden: Default::default(), // E103-M2
            full_renders: Default::default(),
            from_styles: Default::default(),
            base_styles: Default::default(), // E108-M3
            frames_seen: 0,
            list: Default::default(),
            smil: Default::default(),
            children: Default::default(),
            chain: ancestors.iter().cloned().chain([url]).collect(),
            snapshots,
            live: None,
            remote: None,
            seen: 0,
            fonts_seen: Default::default(),
            framed_as: None, // E143-M9
            handles: Default::default(),
            geometry: Default::default(), // E101-M2
            kept: Default::default(), // E103-M5
            view_scroll: Default::default(),
            scroll: 0.0,
            left: Default::default(),
            focus_request: None, // E114-M4
        }
    }

    /// Fire a bubbling DOM event (e.g. `"click"`) at `target` through the
    /// page's script handlers. Returns (`preventDefault()` was called, the
    /// document changed → re-render). Always `(false, false)` for a page from
    /// [`Page::load`] or one without scripts (E78-M3).
    pub fn dispatch_event(&mut self, target: NodeId, event_type: &str) -> (bool, bool) {
        self.dispatch_event_with(target, event_type, &[])
    }

    /// `dispatch_event` with extra string fields on the event object, e.g.
    /// `[("key", "a")]` for `keydown` (E80-M2).
    pub fn dispatch_event_with(
        &mut self,
        target: NodeId,
        event_type: &str,
        init: &[(&str, &str)],
    ) -> (bool, bool) {
        // E99-M5: at an element of a frame — in the frame's realm when this
        // page's script context owns it, else on the frame's own page.
        if let Some((path, node, _)) = frames::realm(self, target, Default::default()) {
            let init = starfish_js::EventInit { strings: init, ..Default::default() };
            return self.dispatch(|s| s.dispatch_event_in_frame(&path, node, event_type, init));
        }
        let forward = |p: &mut Page<'a>, n| p.dispatch_event_with(n, event_type, init);
        if let Some(out) = frames::with(self, target, forward) {
            return out;
        }
        self.dispatch(|s| s.dispatch_event_with(target, event_type, init))
    }

    /// E157-M7: the focus went from `old` to `new`: the events of it. Nothing has
    /// it at `blur`, and a listener that moves it then has the last word. Returns whether
    /// the document changed.
    pub fn focus_moved(&mut self, old: Option<NodeId>, new: Option<NodeId>) -> bool {
        let framed = |n: Option<NodeId>| n.is_some_and(|n| frames::node_of(self, n).is_some());
        if !framed(old) && !framed(new) {
            return self.dispatch(|s| s.move_focus(old, new)).1;
        }
        // shortcut: the frame's element has the focus at `blur` already; move it in the
        // realm of the frame when a page asks there.
        let mut changed = false;
        for (node, types) in [(old, ["blur", "focusout"]), (new, ["focus", "focusin"])] {
            for ty in types {
                changed |= node.is_some_and(|n| self.dispatch_event(n, ty).1);
            }
        }
        changed
    }

    /// E157-M7: the pointer went from an element to another, each with its `chain`:
    /// `mouseleave` and `mouseenter` at all it left and entered with that. Returns whether
    /// the document changed. E177-M1: what left the document since hears of nothing, and
    /// what it was in is not entered again.
    pub fn pointer_moved(
        &mut self,
        left: &[NodeId],
        entered: &[NodeId],
        client: (f32, f32),
        scroll_y: f32,
    ) -> bool {
        let mut changed = false;
        for (of, others, out) in [(left, entered, true), (entered, left, false)] {
            let there = |page: &Self, of: &[NodeId]| of.first().copied().filter(|&n| page.is_connected(n));
            let (node, other) = (there(self, of), there(self, others));
            if let Some(node) = node {
                self.relate(Some(node), other);
                changed |= self.dispatch_mouse(node, if out { "mouseout" } else { "mouseover" }, client, scroll_y).1;
            }
            let mut chain: Vec<NodeId> = of.iter().copied().filter(|n| !others.contains(n)).collect();
            if !out {
                chain.reverse();
            }
            for n in chain {
                if !self.is_connected(n) {
                    continue;
                }
                changed |= self.dispatch_mouse(n, if out { "mouseleave" } else { "mouseenter" }, client, scroll_y).1;
            }
        }
        self.relate(None, None);
        changed
    }

    /// E177-M1: `node` and what it is in, in its own document, from the inside out.
    pub fn chain(&self, node: NodeId) -> Vec<NodeId> {
        std::iter::successors(Some(node), |&n| self.up(n)).collect()
    }

    /// E197-M2: whether `node` is in the scroll container `scroller` (may be it, or in a
    /// frame in it).
    pub fn within(&self, node: NodeId, scroller: NodeId) -> bool {
        match (frames::node_of(self, node), frames::node_of(self, scroller)) {
            (Some((frame, _)), Some((of, scroller))) if frame == of => {
                frames::peek(self, node, |p, n| p.within(n, scroller)).unwrap_or_default()
            }
            (Some((frame, _)), _) => self.within(frame, scroller),
            _ => self.chain(node).contains(&scroller),
        }
    }

    /// E177-M1: the events from now on are those of `pointer`
    /// (`ScriptSession::set_pointer`).
    pub fn set_pointer(&mut self, pointer: Pointer, pointer_only: bool) {
        if let Some(session) = &mut self.session {
            session.set_pointer(pointer, pointer_only);
        }
    }

    /// E177-M1: `node` as its document names it, and the way to its frame.
    fn place_of(&self, node: NodeId) -> (Vec<NodeId>, NodeId) {
        frames::realm(self, node, Default::default()).map_or((Vec::new(), node), |(path, n, _)| (path, n))
    }

    /// E177-M1: the element that captured the pointer in the document `node` is in.
    /// `settle`: an event of the pointer comes next, so captures begin and end now.
    // shortcut: none in a frame in a frame, nor in one with a script context of its own;
    // look there when a page drags in one.
    pub fn captor(&mut self, node: NodeId, settle: bool) -> Option<NodeId> {
        let (path, _) = self.place_of(node);
        let mut found = None;
        self.dispatch(|s| {
            let (captor, out) = s.captor(&path, settle);
            found = captor;
            out
        });
        match path[..] {
            [] => found.filter(|_| frames::node_of(self, node).is_none()),
            [frame] => found.map(|n| self.handles.borrow_mut().id(frame, n)),
            _ => None,
        }
    }

    /// E177-M1: the pointer is no more: a finger that was on `node` left the screen.
    pub fn drop_pointer(&mut self, node: NodeId) {
        let (path, _) = self.place_of(node);
        if let Some(session) = &mut self.session {
            session.drop_pointer(&path);
        }
    }

    /// E177-M2: what a finger on `node` may do: what all elements up to the one that
    /// scrolls allow (Pointer Events §8.1).
    pub fn touch_action(&self, node: NodeId) -> TouchAction {
        if let Some(found) = frames::peek(self, node, |p, n| Some(p.touch_action(n))) {
            return found.unwrap_or(TouchAction::AUTO);
        }
        let frame = self.frame.borrow();
        let Some(styled) = frame.as_ref().map(|f| &f.styled) else { return TouchAction::AUTO };
        use starfish_style::Display;
        let no_box = |d: Display| {
            let part = matches!(d, Display::Inline | Display::TableRow | Display::TableColumn | Display::TableColumnGroup);
            part || d.is_row_group() || d == Display::Contents
        };
        // E178-M1: a finger moves a slider the way it goes.
        let slider = styled.get(node).filter(|_| self.doc.input_kind(node) == Some("range"));
        let mut allowed = match slider.map(|s| s.writing_mode.is_vertical()) {
            Some(false) => TouchAction::PAN_Y,
            Some(true) => TouchAction::PAN_X,
            None => TouchAction::AUTO,
        };
        for n in std::iter::successors(Some(node), |&n| self.doc.composed_parent(n)) {
            let Some(style) = styled.get(n) else { continue };
            // Not on inline text and parts of tables.
            let replaced = matches!(
                self.doc.tag_name(n),
                Some("img" | "svg" | "canvas" | "video" | "iframe" | "object" | "embed" | "input" | "button" | "select" | "textarea")
            );
            if replaced || !no_box(style.display) {
                allowed = allowed.and(style.touch_action);
            }
            if style.overflow.scrolls() && !replaced {
                break;
            }
        }
        allowed
    }

    /// E177-M3: the touch event `ty` at `target`, with the `touches` in the page's
    /// coordinates. Returns like [`Page::dispatch_mouse`].
    pub fn dispatch_touch(
        &mut self,
        target: NodeId,
        ty: &str,
        touches: &[TouchPoint],
        scroll_y: f32,
        cancelable: bool,
    ) -> (bool, bool) {
        let framed = frames::realm(self, target, Default::default());
        if framed.is_none() {
            if let Some((frame, _)) = frames::node_of(self, target) {
                // Those in the same frame, as it sees them.
                let inner = |t: &TouchPoint| {
                    let (_, node) = frames::node_of(self, t.target).filter(|n| n.0 == frame)?;
                    let (client, y) = frames::local(self, t.target, self.on_page(t.client), scroll_y);
                    Some(TouchPoint { target: node, client, page: (client.0, client.1 + y), ..*t })
                };
                let touches: Vec<TouchPoint> = touches.iter().filter_map(inner).collect();
                let forward = |p: &mut Page<'a>, n| {
                    let y = touches.first().map_or(0.0, |t| t.page.1 - t.client.1);
                    p.dispatch_touch(n, ty, &touches, y, cancelable)
                };
                return frames::with(self, target, forward).unwrap_or_default();
            }
        }
        let (path, node) = framed.map_or((Vec::new(), target), |(path, n, _)| (path, n));
        // Only the fingers on the same document are listed.
        let here = |t: &TouchPoint| match frames::realm(self, t.target, (self.on_page(t.client), scroll_y)) {
            Some((of, target, (client, y))) => {
                (of == path).then_some(TouchPoint { target, client, page: (client.0, client.1 + y), ..*t })
            }
            None => path.is_empty().then_some(TouchPoint { page: self.on_page(t.page), ..*t }),
        };
        let touches: Vec<TouchPoint> = touches.iter().filter_map(here).collect();
        self.dispatch(|s| s.dispatch_touch_event_in_frame(&path, node, ty, &touches, !cancelable))
    }

    /// What has the focus as the scripts see it: the shell hears of what they do later.
    fn focused(&self) -> Option<NodeId> {
        let live = self.session.as_ref().map(|s| s.document().interaction());
        live.unwrap_or_else(|| self.doc.interaction()).focus
    }

    /// What `node` is in, in its own document.
    fn up(&self, node: NodeId) -> Option<NodeId> {
        let framed = frames::peek_node(self, node, |p, n| p.up(n));
        framed.unwrap_or_else(|| self.doc.composed_parent(node))
    }

    /// The `relatedTarget` of the events at `node` from now on: `other`, if that is in the
    /// same document.
    // shortcut: none in a frame with a script context of its own; hand it on when a page
    // tells moves in such a frame apart.
    fn relate(&mut self, node: Option<NodeId>, other: Option<NodeId>) {
        let at = |n| match frames::realm(self, n, Default::default()) {
            Some((path, n, _)) => (path, n),
            None => (Vec::new(), n),
        };
        let other = node.zip(other).map(|(n, o)| (at(n), at(o)));
        if let Some(session) = &mut self.session {
            session.set_related(other.filter(|(n, o)| n.0 == o.0).map(|(_, o)| o.1));
        }
    }

    /// E105-M4: the Ctrl, Shift and Alt keys are held, or not, from now on.
    pub fn set_modifiers(&mut self, held: [bool; 3]) {
        if let Some(session) = &mut self.session {
            session.set_modifiers(held);
        }
    }

    /// Run one host dispatch on the live session: report its console output
    /// and refresh the render copy when it changed the document. Returns
    /// (default prevented, document changed).
    fn dispatch(
        &mut self,
        f: impl FnOnce(&mut starfish_js::ScriptSession) -> starfish_js::EventOutcome,
    ) -> (bool, bool) {
        let Some(session) = &mut self.session else {
            return (false, false);
        };
        let before = session.document().mutation_version();
        let out = f(session);
        report_console(&out.console, &out.errors, self.chain.len() > 1);
        let changed = session.document().mutation_version() != before;
        if changed {
            self.sync();
        }
        // E99-M2: or a frame's document did.
        (out.default_prevented, changed || frames::resync(self))
    }

    /// E105-M3: the document as it is after the scripts so far.
    pub fn document(&self) -> &Document {
        &self.doc
    }

    /// E105-M3: the document node.
    pub fn root(&self) -> NodeId {
        self.doc.root()
    }

    /// E105-M2: do something in the script context of a page from `load_live`
    /// (`ScriptSession::evaluate`…) and take over what it did to the document.
    /// `None` for another page.
    #[cfg(feature = "js")]
    pub fn with_script<R>(
        &mut self,
        f: impl FnOnce(&mut starfish_js::ScriptSession) -> (R, starfish_js::EventOutcome),
    ) -> Option<R> {
        let mut result = None;
        self.dispatch(|session| {
            let (value, outcome) = f(session);
            result = Some(value);
            outcome
        });
        result
    }

    /// E105-M2: the script context, for what does not touch the document
    /// (released handles, messages); the rest goes through `with_script`.
    #[cfg(feature = "js")]
    pub fn script_session(&mut self) -> Option<&mut starfish_js::ScriptSession> {
        self.session.as_mut()
    }

    /// Refresh the render copy of the DOM (and the author sheets) from the
    /// live session document after it changed. No-op for a non-live page.
    // shortcut: the render copy is re-cloned per mutating event; share the
    // session's document when event-heavy pages lag.
    fn sync(&mut self) {
        self.sync_noted(false)
    }

    /// E103-M2: `sync`; `noted`: a page without a live document had its
    /// changes recorded on the stale frame (`mutate`). Otherwise its
    /// document was replaced by unknown means (a frame's snapshot): nothing
    /// of the frame is reused.
    fn sync_noted(&mut self, noted: bool) {
        // E92-M4: the DOM content (or sheets) may differ from the kept frame's.
        let mut clock = frame_clock(); // E103-M1
        // E103-M1: the frame is kept aside with what changed (`mutate` /
        // the copy below note the nodes).
        if let Some(frame) = self.frame.get_mut().take() {
            *self.stale.get_mut() = Some(Stale::of(frame)); // E103-M2
        }
        *self.smil.get_mut() = None; // E100-M3
        *self.base_styles.get_mut() = None; // E108-M3
        // E103-M2: only the nodes that differ are copied (was a clone).
        let interaction = self.doc.interaction();
        let changes = if let Some(session) = &self.session {
            Some(self.doc.copy_from(&session.document()))
        } else if let Some(remote) = &self.remote {
            // E99-M5: a frame of a script context: its realm's document.
            let live = remote.borrow();
            self.seen = live.mutation_version();
            Some(self.doc.copy_from(&live))
        } else {
            if let Some(stale) = self.stale.get_mut().as_mut().filter(|_| !noted) {
                stale.sheets = true;
            }
            None
        };
        if let Some(changes) = changes {
            self.doc.set_interaction(interaction);
            self.note(changes); // E103-M1
        }
        lap(&mut clock, "sync: document copy");
        // E152-M3: a script loaded fonts, or put others in.
        if self.fonts.changes() != self.fonts_seen.get() {
            if let Some(stale) = self.stale.get_mut() {
                stale.sheets = true;
            }
        }
        // A handler may have injected a <style>/<link>. E103-M2: the sheets
        // (so the cascade's rule index, and the pre-script styles made with
        // them) are kept while what they were collected from is the same.
        let sources = mutation::sheet_sources(&self.doc);
        if sources != self.sheet_sources {
            self.sheet_sources = sources;
            if let Some(stale) = self.stale.get_mut() {
                stale.sheets = true;
            }
            *self.from_styles.get_mut() = None; // E94-M5
            self.author = collect_author_sheets(&self.doc, &self.base, &*self.loader);
            set_font_faces(&self.fonts, &self.author, &self.base); // E152-M3
            lap(&mut clock, "sync: author sheets");
            self.dynamic = uses_interaction_state(&self.author);
            lap(&mut clock, "sync: interaction-state scan");
        } else if mutation::check() {
            let again = collect_author_sheets(&self.doc, &self.base, &*self.loader);
            let same = format!("{again:?}") == format!("{:?}", self.author);
            assert!(same, "STARFISH_CHECK_INCREMENTAL: the kept author sheets are stale");
        }
        frames::resync(self); // E99-M2
        lap(&mut clock, "sync: frames");
    }

    /// E103-M1: record on the stale frame the nodes of `self.doc` that
    /// differ from `old`, the document it was a moment ago.
    fn note_changes(&mut self, old: &Document) {
        let Some(stale) = self.stale.get_mut() else {
            return;
        };
        let changed = self.doc.changed_since(old);
        // E103-M2: with what each was.
        let was = |n: NodeId| (n.index() < old.node_count()).then(|| old.node(n).clone());
        for &n in &changed {
            stale.was.entry(n).or_insert_with(|| was(n));
        }
        let doc = &self.doc;
        // A sheet's node, or the text of a `<style>`.
        let sheet = |n: NodeId| {
            let tag = |n| matches!(doc.tag_name(n), Some("style" | "link"));
            let was = n.index() < old.node_count() && matches!(old.tag_name(n), Some("style" | "link"));
            tag(n) || doc.parent(n).is_some_and(tag) || was
        };
        stale.sheets |= changed.iter().any(|&n| sheet(n));
        // E103-M5: whether a node changed in more than its `style` / `class`.
        self.kept.get_mut().boxes |= changed.iter().any(|&n| !paint_only::style_only(doc, old, n));
        stale.nodes.extend(changed);
        stale.nodes.sort_unstable_by_key(|n| n.index());
        stale.nodes.dedup();
    }

    /// E103-M2: `note_changes` for the nodes `Document::copy_from` replaced.
    fn note(&mut self, changes: Vec<(NodeId, Option<starfish_dom::Node>)>) {
        let Some(stale) = self.stale.get_mut() else {
            return;
        };
        // A sheet's node, or the text of a `<style>` (`sync` compares the
        // sheets' sources besides).
        let doc = &self.doc;
        let tag = |n| matches!(doc.tag_name(n), Some("style" | "link"));
        for (n, was) in changes {
            let old = matches!(was.as_ref().map(|o| &o.kind),
                Some(NodeKind::Element(e)) if matches!(&*e.name, "style" | "link"));
            stale.sheets |= old || tag(n) || doc.parent(n).is_some_and(tag);
            // E103-M6: as `note_changes` — a node changed in more than its
            // `style` / `class` (E103-M5).
            self.kept.get_mut().boxes |= !paint_only::style_only_node(doc.node(n), was.as_ref());
            stale.nodes.push(n);
            stale.was.entry(n).or_insert(was);
        }
        stale.nodes.sort_unstable_by_key(|n| n.index());
        stale.nodes.dedup();
    }

    /// Apply a host-side DOM mutation (a default action such as toggling a
    /// checkbox or typing) to the document scripts see — the live session's
    /// when there is one — and refresh the render copy. Returns whether the
    /// document changed (E79-M1).
    fn mutate(&mut self, f: impl FnOnce(&mut Document)) -> bool {
        // E99-M5: for a frame of a script context, its realm's document.
        let mut edited = None; // E103-M1: the document before an edit in place
        let mut in_place = false; // E103-M2
        let remote = || self.remote.as_ref().map(|r| r.borrow_mut());
        let changed = match self.session.as_ref().map(|s| s.document_mut()).or_else(remote) {
            Some(mut doc) => {
                let before = doc.mutation_version();
                f(&mut doc);
                doc.mutation_version() != before
            }
            None => {
                // E103-M1: the document is edited in place; keep what it was
                // while a frame of it could be reused.
                let kept = self.frame.borrow().is_some() || self.stale.borrow().is_some();
                in_place = true;
                edited = kept.then(|| self.doc.clone());
                let before = self.doc.mutation_version();
                f(&mut self.doc);
                self.doc.mutation_version() != before
            }
        };
        if let Some(old) = edited.filter(|_| changed) {
            // As `sync` (below) retires the frame, with what changed.
            if let Some(frame) = self.frame.get_mut().take() {
                *self.stale.get_mut() = Some(Stale::of(frame)); // E103-M2
            }
            self.note_changes(&old);
        }
        if changed {
            self.sync_noted(in_place); // E103-M2
        }
        changed
    }

    /// E101-M1: the document's selection (`Document::selection` of the
    /// document scripts see).
    pub fn selection(&self) -> Option<DocSelection> {
        self.doc.selection()
    }

    /// E101-M1: set the document's selection (a drag, a double click) in the
    /// document scripts see. Returns whether it changed.
    // shortcut: the top document only — a selection inside an `<iframe>`
    // needs the frame routing of `frames::with`, when frames are selectable.
    pub fn select(&mut self, selection: Option<DocSelection>) -> bool {
        let changed = self.mutate(|d| d.set_selection(selection));
        if changed {
            // E101-M2: scripts hear of it.
            self.dispatch_event(self.doc.root(), "selectionchange");
        }
        changed
    }

    /// E101-M1: the selected text (`Document::selected_text`).
    pub fn selected_text(&self) -> String {
        self.doc.selected_text()
    }

    /// E101-M1: the text position nearest the page-space point, from the
    /// last `render`'s layout: a `Text` node and a UTF-16 offset in it.
    /// `None` when no text is laid out (or nothing was rendered yet).
    // E101-M2: also `None` when the document changed since that render
    // before anything asked for a position (the selection itself may change).
    pub fn position_at(&self, page: (f32, f32)) -> Option<Position> {
        selection::position_at(self, page)
    }

    /// E153-M9: the caret's place for a press on `over`, `at` being the text nearest to it: in
    /// an editing host an empty block has one of its own.
    pub fn caret_place(&self, over: NodeId, at: Option<Position>) -> Option<Position> {
        if frames::peek_node(self, over, |_, n| Some(n)).is_some() {
            return at;
        }
        let doc = &self.doc;
        let inside = |p: Position| std::iter::successors(Some(p.node), |&n| doc.parent(n)).any(|n| n == over);
        let holds = |n: NodeId| {
            const NOT: [&str; 7] = ["br", "img", "hr", "input", "textarea", "select", "button"];
            doc.tag_name(n).is_some_and(|t| !NOT.contains(&t))
        };
        if at.is_some_and(inside) || !holds(over) || starfish_dom::editing::editing_host(doc, over).is_none() {
            return at;
        }
        let down = |&n: &NodeId| doc.first_child(n).filter(|&c| holds(c));
        let node = std::iter::successors(Some(over), down).last()?;
        Some(Position { node, offset: 0 })
    }

    /// E156-M3: the innermost node both are in, on one page; the document when a modal
    /// dialog has all else inert.
    pub fn common(&self, a: NodeId, b: NodeId) -> Option<NodeId> {
        let (of_a, of_b) = (frames::node_of(self, a), frames::node_of(self, b));
        if of_a.map(|n| n.0) != of_b.map(|n| n.0) {
            return None;
        }
        if let Some((_, b)) = of_b {
            return frames::peek_node(self, a, |p, a| p.common(a, b))?;
        }
        let up = |n| std::iter::successors(Some(n), |&n| self.doc.composed_parent(n));
        let over: Vec<NodeId> = up(b).collect();
        up(a).find(|n| over.contains(n))
    }

    /// E156-M4: whether a press on `node` leaves the selection as it is: on a control
    /// that is no text, a picture, and what may not be selected.
    pub fn keeps_selection(&self, node: NodeId) -> bool {
        if let Some(found) = frames::peek(self, node, |p, n| p.keeps_selection(n)) {
            return found;
        }
        let doc = &self.doc;
        if starfish_dom::editing::editing_host(doc, node).is_some() {
            return false;
        }
        let mut up = std::iter::successors(Some(node), |&n| doc.parent(n));
        up.any(|n| match doc.tag_name(n) {
            Some("button" | "select" | "img" | "canvas" | "video") => true,
            Some("input") => self.text_control(n).is_none(),
            _ => false,
        }) || self.frame.borrow().as_ref().is_some_and(|f| !selection::selectable(&f.styled, doc, node))
    }

    /// E101-M1: where a caret at `position` is painted: a thin page-space
    /// rect, from the last `render`'s layout. `None` when it is not rendered.
    pub fn position_rect(&self, position: Position) -> Option<Rect> {
        selection::position_rect(self, position)
    }

    /// The default action of a click on `node` (after its `click` event was
    /// not cancelled): toggle a checkbox, select a radio, forward a `<label>`
    /// to its control… Returns whether the document changed (E79).
    pub fn activate(&mut self, node: NodeId) -> bool {
        if let Some(out) = frames::with(self, node, |p, n| p.activate(n)) {
            return out; // E99-M5
        }
        self.mutate(|doc| activate_default(doc, node))
    }

    /// E108-M5: the legacy pre-activation of a click on `node`: `activate`
    /// before the `click` event runs, so its listeners see the new state.
    /// Returns the checkedness it changed, for `undo_activation` when the
    /// event is cancelled; `None` when nothing changed.
    pub fn pre_activate(&mut self, node: NodeId) -> Option<Vec<(NodeId, bool)>> {
        if let Some(out) = frames::with(self, node, |p, n| p.pre_activate(n)) {
            return out;
        }
        activation_target(&self.doc, node)?;
        let doc = &self.doc;
        let before = subtree(doc, doc.root())
            .into_iter()
            .filter(|&n| choice_input(doc, n).is_some())
            .map(|n| (n, doc.checkedness(n)))
            .collect();
        self.activate(node).then_some(before)
    }

    /// E108-M5: put back the checkedness `pre_activate(node)` changed.
    pub fn undo_activation(&mut self, node: NodeId, before: &[(NodeId, bool)]) {
        if frames::with(self, node, |p, n| p.undo_activation(n, before)).is_some() {
            return;
        }
        self.mutate(|doc| {
            for &(n, checked) in before {
                if doc.checkedness(n) != checked {
                    doc.update_control_state(n, |s| s.checked = Some(checked)); // E114-M1
                }
            }
        });
    }

    /// The checkbox / radio control `activate(node)` acts on (after label
    /// resolution), so `input` / `change` fire at the control rather than at
    /// the clicked label; `None` when `node` leads to no enabled one. A radio
    /// that is already checked is still returned, though `activate` then
    /// changes nothing (E80-M2).
    pub fn activation_target(&self, node: NodeId) -> Option<NodeId> {
        if let Some(found) = frames::peek_node(self, node, |p, n| p.activation_target(n)) {
            return found; // E99-M5
        }
        activation_target(&self.doc, node)
    }

    /// E153-M3: the enabled control a click on `node` goes on to, `node` being in its label.
    pub fn labeled(&self, node: NodeId) -> Option<NodeId> {
        if let Some(found) = frames::peek_node(self, node, |p, n| p.labeled(n)) {
            return found;
        }
        labeled(&self.doc, node)
    }

    /// E157-M7: whether `node` has the focus and cannot keep it. (A script may have moved
    /// the focus on already, which the shell has yet to hear.)
    pub fn loses_focus(&self, node: NodeId) -> bool {
        (frames::node_of(self, node).is_some() || self.focused() == Some(node)) && !self.shows(node)
    }

    /// E153-M3: whether the last render shows `node`; what it does not cannot have the
    /// focus (HTML's "focus fixup"), nor, since E157-M6, what is invisible, disabled or
    /// inert.
    pub fn shows(&self, node: NodeId) -> bool {
        if let Some(shows) = frames::peek(self, node, |p, n| Some(p.shows(n))) {
            return shows.unwrap_or(true);
        }
        let (frame, stale) = (self.frame.borrow(), self.stale.borrow());
        let last = frame.as_ref().or(stale.as_ref().map(|s| &s.frame));
        let visible = |f: &Frame| {
            f.styled.get(node).is_none_or(|s| s.visibility == starfish_style::Visibility::Visible)
        };
        last.is_none_or(|f| f.styled.rendered(&self.doc, node, false) && visible(f))
            && !self.doc.form_disabled(node)
            && !self.doc.is_inert(node)
    }

    /// E153-M3: whether Space clicks `node`: a button, a checkbox, a radio, a summary.
    pub fn takes_space(&self, node: NodeId) -> bool {
        if let Some(takes) = frames::peek(self, node, |p, n| Some(p.takes_space(n))) {
            return takes.unwrap_or(false);
        }
        const KINDS: [&str; 7] = ["button", "submit", "reset", "checkbox", "radio", "file", "color"];
        let kind = self.doc.get_attribute(node, "type").unwrap_or("").to_ascii_lowercase();
        let clicks = match self.doc.tag_name(node) {
            Some("button" | "summary") => true,
            Some("input") => KINDS.contains(&kind.as_str()),
            _ => false,
        };
        clicks && self.doc.get_attribute(node, "disabled").is_none()
    }

    /// Whether `node` is an editable text control, and of which kind:
    /// `Some(false)` = single-line (`<input>` of a text-like type),
    /// `Some(true)` = multi-line (`<textarea>`), `None` = not a text control /
    /// disabled / readonly (E80-M2).
    pub fn text_control(&self, node: NodeId) -> Option<bool> {
        if let Some(kind) = frames::peek(self, node, |p, n| p.text_control(n)) {
            return kind; // E99-M5
        }
        text_value(&self.doc, node).map(|_| self.doc.tag_name(node) == Some("textarea"))
    }

    /// Type `text` into the text control `node` (an `<input>` of a text-like
    /// type or a `<textarea>`), at its caret. Returns whether the document
    /// changed (E79).
    pub fn insert_text(&mut self, node: NodeId, text: &str) -> bool {
        if let Some(out) = frames::with(self, node, |p, n| p.insert_text(n, text)) {
            return out; // E99-M5
        }
        // E101-M4: in an editing host, at the document selection.
        if let Some(out) = self.edit_host(node, starfish_dom::editing::Edit::InsertText(text)) {
            return out;
        }
        self.mutate(|doc| {
            let Some(mut value) = text_value(doc, node) else {
                return;
            };
            // E101-M3: the typed text replaces the selection.
            let (start, end, _) = sel_at(doc, node, &value);
            let input = doc.tag_name(node) == Some("input");
            let number = doc.input_kind(node) == Some("number"); // E114-M4
            let kept = value.chars().count() - (end - start);
            let room = doc
                .get_attribute(node, "maxlength")
                .filter(|_| !number) // E114-M4: `maxlength` does not apply to numbers
                .and_then(|m| m.trim().parse::<usize>().ok())
                .map_or(usize::MAX, |m| m.saturating_sub(kept));
            let typed = text.chars().filter(|&c| c != '\r' && !(input && c == '\n'));
            let mut typed: String = typed.take(room).collect();
            if number {
                typed = number_signs(&value, start, end, &typed);
            }
            if !typed.is_empty() {
                value.replace_range(byte_at(&value, start)..byte_at(&value, end), &typed);
                set_text_value(doc, node, &value);
                let at = start + typed.chars().count();
                set_sel(doc, node, &value, at, at);
            }
        })
    }

    /// Delete the character before the caret of the text control `node`
    /// (Backspace). Returns whether the document changed (E79).
    pub fn delete_backward(&mut self, node: NodeId) -> bool {
        self.delete_char(node, 1)
    }

    /// E193-M1: Ctrl+Backspace, or with `forward` Ctrl+Delete, with nothing selected.
    pub fn delete_word(&mut self, node: NodeId, forward: bool) -> bool {
        use starfish_dom::editing::Edit::{DeleteWordBackward, DeleteWordForward};
        if let Some(out) = frames::with(self, node, |p, n| p.delete_word(n, forward)) {
            return out;
        }
        if let Some(out) = self.edit_host(node, if forward { DeleteWordForward } else { DeleteWordBackward }) {
            return out;
        }
        self.mutate(|doc| {
            let Some(mut value) = text_value(doc, node) else { return };
            let chars: Vec<char> = value.chars().collect();
            let old = sel_at(doc, node, &value).2;
            let to = word_end(&chars, old, forward);
            let (from, to) = (old.min(to), old.max(to));
            if from < to {
                value.replace_range(byte_at(&value, from)..byte_at(&value, to), "");
                set_text_value(doc, node, &value);
                set_sel(doc, node, &value, from, from);
            }
        })
    }

    /// Delete the char `back` (0 or 1) chars before the caret of `node`,
    /// leaving the caret where that char was. E101-M3: with a selection,
    /// delete the selected chars instead.
    fn delete_char(&mut self, node: NodeId, back: usize) -> bool {
        if let Some(out) = frames::with(self, node, |p, n| p.delete_char(n, back)) {
            return out; // E99-M5
        }
        // E101-M4: in an editing host, the selection or a character of it.
        use starfish_dom::editing::Edit::{DeleteBackward, DeleteForward};
        let edit = if back == 1 { DeleteBackward } else { DeleteForward };
        if let Some(out) = self.edit_host(node, edit) {
            return out;
        }
        self.mutate(|doc| {
            let Some(mut value) = text_value(doc, node) else {
                return;
            };
            let (start, mut end, _) = sel_at(doc, node, &value);
            let at = if start < end { Some(start) } else { start.checked_sub(back) };
            let Some(at) = at.filter(|&at| at < value.chars().count()) else {
                return;
            };
            end = end.max(at + 1);
            value.replace_range(byte_at(&value, at)..byte_at(&value, end), "");
            set_text_value(doc, node, &value);
            set_sel(doc, node, &value, at, at);
        })
    }

    /// E101-M3: select the chars from `anchor` to `focus` (the caret) of
    /// the text control `node` in the document scripts see. Returns whether
    /// the selection changed.
    // shortcut: a caret move re-syncs the render copy like an edit does
    // (`mutate`), which re-collects the sheets; give the selection its own
    // version when arrow keys lag on large live pages.
    fn put_sel(&mut self, node: NodeId, value: &str, anchor: usize, focus: usize) -> bool {
        let now = (anchor.min(focus), anchor.max(focus), focus);
        now != sel_at(&self.doc, node, value)
            && self.mutate(|doc| set_sel(doc, node, value, anchor, focus))
    }

    /// E105-M3: change what `@media` is told; the next `render` shows it.
    // shortcut: the page only (its scripts learn of it from `set_view`); tell
    // frames when an embedder switches mid-page.
    pub fn set_prefs(&mut self, prefs: MediaPrefs) {
        self.prefs = prefs;
        self.frame.take();
        self.stale.take();
        self.from_styles.take();
        self.base_styles.take();
    }

    /// E105-M3b: the window showing the page is `size` big and scrolled by
    /// `scroll_y` in a page `page_height` high (`None`: not painted yet).
    /// Scripts hear of what changed. Returns whether the document changed or
    /// looks different.
    pub fn set_view(&mut self, size: (f32, f32), scroll_y: f32, page_height: Option<f32>) -> bool {
        let prefs = MediaPrefs { height: Some(size.1), ..self.prefs };
        let taller = prefs != self.prefs;
        if taller {
            self.set_prefs(prefs);
        }
        let viewport = Viewport::new(size.0, prefs);
        let scroll = (self.left.get(), scroll_y);
        // E225-M2: unless a script did it, the user scrolled.
        // shortcut: so did one who went to a fragment of a page without scripts.
        let was = self.view_scroll.replace(scroll);
        let by = (scroll.0 - was.0, scroll.1 - was.1);
        let scripts = || self.session.as_ref().and_then(|s| s.window_scroll()) == Some(scroll);
        let mut turned = false;
        if by != (0.0, 0.0) && self.kept.borrow().asks_scroll && !scripts() {
            let html = self.doc.children(self.doc.root()).into_iter().find(|&c| self.doc.tag_name(c).is_some());
            turned = self.mutate(|doc| html.into_iter().for_each(|html| doc.scrolled_by(html, by.0, by.1)));
        }
        self.dispatch(|s| s.set_view(viewport, scroll, page_height)).1 || taller || turned
    }

    /// E185: the window is shown `scale` times as large, from `at` on. Returns whether the
    /// document changed.
    pub fn set_zoom(&mut self, scale: f32, at: (f32, f32)) -> bool {
        self.dispatch(|s| s.set_zoom(scale, at)).1
    }

    /// E108-M8: the window shows the page from `y` on. Returns whether it has to
    /// be painted again: it has boxes that stay in the window.
    pub fn scroll_to(&mut self, y: f32) -> bool {
        self.scroll = y;
        self.scrolled()
    }

    /// E197-M1: the window shows the page from the column `x` on: it is painted, and
    /// what [`PageInfo`] lists is, `x` further to the left. Returns whether it has to be
    /// painted again.
    pub fn scroll_x(&self, x: f32) -> bool {
        self.left.set(x);
        self.scrolled()
    }

    /// E197-M1: the point `at` of what is painted, on the page.
    pub fn on_page(&self, at: (f32, f32)) -> (f32, f32) {
        (at.0 + self.left.get(), at.1)
    }

    /// E108-M6: where the window shows the page from.
    pub fn scroll(&self) -> f32 {
        self.scroll
    }

    fn scrolled(&self) -> bool {
        let kept = self.kept.borrow();
        (kept.follows || kept.asks_scroll || kept.anchors) && kept.scroll != self.scroll || kept.left != self.left.get()
    }

    /// Let `seconds` of real time pass for the page's scripts: run the timers
    /// and animation-frame callbacks that became due. Returns whether the
    /// document changed (E79).
    pub fn advance(&mut self, seconds: f32) -> bool {
        let frames = frames::advance(self, seconds); // E99-M2: the frames' own clocks
        let Some(session) = &mut self.session else {
            return frames;
        };
        let before = session.document().mutation_version();
        let out = session.advance(seconds as f64 * 1000.0);
        report_console(&out.console, &out.errors, self.chain.len() > 1);
        let changed = session.document().mutation_version() != before;
        if changed {
            self.sync();
        }
        // E99-M2: or a frame's document did.
        changed || frames::resync(self) | frames
    }

    /// Set the user-interaction state the next `render` styles against
    /// (`:hover`/`:active`/`:focus`/`:target`) (E77-M1).
    /// Returns whether the page has rules that depend on that state, i.e.
    /// whether a re-render can look different (E77-M5) or move the caret.
    pub fn set_interaction(&mut self, i: Interaction) -> bool {
        // E99-M5: an element of a frame is that frame's business; the page
        // itself sees its `<iframe>` hovered / pressed / focused.
        let (i, frames) = frames::interact(self, i);
        // Focus entering or leaving a text control moves `PageInfo::caret`.
        let old = self.doc.interaction().focus;
        let caret = old != i.focus
            && [old, i.focus].iter().flatten().any(|&n| self.text_control(n).is_some());
        let version = self.doc.mutation_version();
        self.doc.set_interaction(i);
        // E95-M2: the frame stays current but for the interaction state.
        if let Some(f) = self
            .frame
            .get_mut()
            .as_mut()
            .filter(|f| f.version == version)
        {
            f.version = self.doc.mutation_version();
        }
        // Scripts see it too (`document.activeElement`, `matches(':hover')`).
        if let Some(session) = &mut self.session {
            session.document_mut().set_interaction(i);
            if self.dynamic {
                session.style_change(); // E139-M2: a transition starts now
            }
        } else if let Some(remote) = &self.remote {
            // E99-M5: a frame's scripts see it in their realm's document.
            let mut live = remote.borrow_mut();
            live.set_interaction(i);
            self.seen = live.mutation_version();
        }
        self.dynamic || caret || frames
    }

    /// Move the caret of the editable text control `node` (E84). The caret is
    /// a character offset into its value; it starts at the end, follows
    /// `insert_text` / `delete_backward`, and returns to the end when the
    /// value is changed by anything else. Returns whether it moved.
    pub fn move_caret(&mut self, node: NodeId, to: CaretMove) -> bool {
        self.step_caret(node, to, false)
    }

    /// E101-M3: `move_caret`; `extend` (Shift) keeps the other end of the
    /// selection where it is, else the selection collapses to the caret.
    fn step_caret(&mut self, node: NodeId, to: CaretMove, extend: bool) -> bool {
        if let Some(out) = frames::with(self, node, |p, n| p.step_caret(n, to, extend)) {
            return out; // E99-M5
        }
        // E114-M4: in a radio group, the arrow keys move and check.
        if self.doc.input_kind(node) == Some("radio") {
            return self.radio_arrow(node, to);
        }
        // E101-M4: in an editing host, the document selection is the caret.
        if let Some(out) = self.move_host_caret(node, to, extend) {
            return out;
        }
        let Some(value) = text_value(&self.doc, node) else {
            return false;
        };
        let chars: Vec<char> = value.chars().collect();
        let (start, end, old) = sel_at(&self.doc, node, &value);
        // Home / End stay on a textarea's current (explicit-newline) line.
        let nl = |c: &char| *c == '\n' && self.doc.tag_name(node) == Some("textarea");
        let new = match to {
            // E101-M3: without Shift, Left / Right leave a selection at its edge.
            CaretMove::Left if !extend && start < end => start,
            CaretMove::Right if !extend && start < end => end,
            CaretMove::WordLeft | CaretMove::WordRight => word_end(&chars, old, to == CaretMove::WordRight),
            CaretMove::Left => old.saturating_sub(1),
            CaretMove::Right => (old + 1).min(chars.len()),
            CaretMove::Home => chars[..old].iter().rposition(nl).map_or(0, |i| i + 1),
            CaretMove::End => chars[old..].iter().position(nl).map_or(chars.len(), |i| old + i),
            CaretMove::Up | CaretMove::Down => line_off(&chars, old, to == CaretMove::Down, nl).unwrap_or(old),
        };
        let anchor = match extend {
            true if old == start => end,
            true => start,
            false => new,
        };
        self.put_sel(node, &value, anchor, new)
    }

    /// E114-M4: an arrow key at radio `node` (`Left`: Left / Up, `Right`:
    /// Right / Down): the next focusable radio of its group in tree order,
    /// wrapping, gets the focus and a click (Chrome's simulated click: the
    /// click event, then the check with `input` and `change`). Returns whether
    /// another radio was found.
    // shortcut: the shell moves the focus after the click's events (asked
    // through `take_requests`), and in a frame it is not asked; move it first
    // when a listener reads `activeElement`.
    fn radio_arrow(&mut self, node: NodeId, to: CaretMove) -> bool {
        let group: Vec<NodeId> = self
            .doc
            .radio_group(node)
            .into_iter()
            .filter(|&r| self.focusable(r))
            .collect();
        let Some(at) = group.iter().position(|&r| r == node) else {
            return false;
        };
        let next = match to {
            CaretMove::Left | CaretMove::Up => group[(at + group.len() - 1) % group.len()],
            CaretMove::Right | CaretMove::Down => group[(at + 1) % group.len()],
            _ => node,
        };
        if next == node {
            return false;
        }
        self.focus_request = Some(next);
        let before = self.pre_activate(next);
        let (prevented, _) = self.dispatch_event(next, "click");
        match before {
            Some(before) if prevented => self.undo_activation(next, &before),
            Some(_) => {
                self.dispatch_event(next, "input");
                self.dispatch_event(next, "change");
            }
            None => {}
        }
        true
    }

    /// Put the caret of the text control `node` at the character boundary
    /// nearest the page-space point (a click). Returns whether it moved.
    /// Always false unless `node` was the focused control in the last
    /// `render`, whose geometry this uses.
    pub fn place_caret(&mut self, node: NodeId, page: (f32, f32)) -> bool {
        // E99-M5: in a frame, the point in the frame's page space.
        let ((x, y), scroll) = frames::local(self, node, page, 0.0);
        if let Some(out) = frames::with(self, node, |p, n| p.place_caret(n, (x, y + scroll))) {
            return out;
        }
        let Some((value, at, _)) = self.offset_at(node, page) else {
            return false;
        };
        self.put_sel(node, &value, at, at)
    }

    /// The value of the focused text control `node`, the char offset in it nearest to the
    /// page-space point, and whether that point is on selected text (E181-M1).
    fn offset_at(&self, node: NodeId, page: (f32, f32)) -> Option<(String, usize, bool)> {
        let (_, cb, sp, style) = self.caret_box.borrow().clone().filter(|c| c.0 == node)?;
        let value = text_value(&self.doc, node)?;
        // Page space → the control's layout space.
        let (x, y) = sp.back(page).unwrap_or(page);
        let q = caret_font(&style);
        let width = |s: &str| self.fonts.advance_width(s, &q);
        let lines = caret_lines(&self.doc, node, &value, cb.width, &width);
        let below = (y - cb.y) / display::control_row_height(&style, &self.fonts);
        let row = (below as usize).min(lines.len() - 1);
        let left = cb.x
            + display::control_line_x(&self.doc, node, &style, cb.width, &lines[row].1, &width);
        let line = lines[row].1.chars().collect::<Vec<_>>();
        // shortcut: O(n²) — every prefix is measured from scratch; measure
        // incrementally when clicks in long values lag.
        let edge = |col: usize| left + width(&line[..col].iter().collect::<String>());
        let dist = |col: usize| (edge(col) - x).abs();
        let col = (0..=line.len()).map(|c| (dist(c), c)).min_by(|a, b| a.0.total_cmp(&b.0));
        let first = lines[row].0;
        let (start, end, _) = sel_at(&self.doc, node, &value);
        let [from, to] = [start, end].map(|o| o.saturating_sub(first).min(line.len()));
        let selected = from < to && below >= 0.0 && below < lines.len() as f32 && x >= edge(from) && x < edge(to);
        Some((value, first + col.map_or(0, |c| c.1), selected))
    }

    /// Delete the character after the caret (the Delete key). Returns whether
    /// the value changed.
    pub fn delete_forward(&mut self, node: NodeId) -> bool {
        self.delete_char(node, 0)
    }

    /// Fire a mouse event (`mousedown`, `mousemove`, `mouseover`…) at `node`
    /// with viewport coordinates (`clientX`/`clientY`) and the page scroll
    /// offset (for `pageX`/`pageY`). Returns (default prevented, document
    /// changed) like [`Page::dispatch_event`] (E82).
    pub fn dispatch_mouse(
        &mut self,
        node: NodeId,
        event_type: &str,
        client: (f32, f32),
        scroll_y: f32,
    ) -> (bool, bool) {
        self.dispatch_pointing(node, event_type, 0, client, scroll_y, None)
    }

    /// E177-M4: [`Page::dispatch_mouse`] of another button (`MouseEvent.button`).
    pub fn dispatch_button(
        &mut self,
        node: NodeId,
        event_type: &str,
        button: i16,
        client: (f32, f32),
        scroll_y: f32,
    ) -> (bool, bool) {
        self.dispatch_pointing(node, event_type, button, client, scroll_y, None)
    }

    /// E108-M5: whether `node` (a frame's too) is in its document; a frame's
    /// node this page cannot ask about counts as in.
    pub fn is_connected(&self, node: NodeId) -> bool {
        match frames::peek(self, node, |p, n| Some(p.is_connected(n))) {
            Some(inner) => inner.unwrap_or(true),
            // A handle of a frame whose realm this page's context owns.
            None => node.index() >= self.doc.node_count() || self.doc.is_connected(node),
        }
    }

    /// E108-M5: a `wheel` event at `node`, the wheel turned by `delta` px.
    pub fn dispatch_wheel(&mut self, node: NodeId, client: (f32, f32), scroll_y: f32, delta: (f32, f32)) -> (bool, bool) {
        self.dispatch_pointing(node, "wheel", 0, client, scroll_y, Some(delta))
    }

    fn dispatch_pointing(
        &mut self,
        node: NodeId,
        event_type: &str,
        button: i16,
        client: (f32, f32),
        scroll_y: f32,
        wheel: Option<(f32, f32)>,
    ) -> (bool, bool) {
        // E99-M5: at an element of a frame, with the frame's coordinates —
        // in the frame's realm when this page's script context owns it,
        // else on the frame's own page.
        let framed = frames::realm(self, node, (self.on_page(client), scroll_y));
        if framed.is_none() {
            let (client, scroll_y) = frames::local(self, node, self.on_page(client), scroll_y);
            let forward = |p: &mut Page<'a>, n| p.dispatch_pointing(n, event_type, button, client, scroll_y, wheel);
            if let Some(out) = frames::with(self, node, forward) {
                return out;
            }
        }
        let (path, node, (client, scroll_y)) =
            framed.unwrap_or((Vec::new(), node, (client, scroll_y)));
        let (x, y) = (client.0 as f64, client.1 as f64);
        let detail = match event_type {
            "click" | "mousedown" | "mouseup" | "auxclick" => 1,
            "dblclick" => 2,
            _ => 0,
        };
        let left = if path.is_empty() { self.left.get() as f64 } else { 0.0 };
        let at = ((x, y), (x + left, y + scroll_y as f64));
        self.dispatch(|s| match wheel {
            Some((dx, dy)) => s.dispatch_wheel_event_in_frame(&path, node, at, (dx as f64, dy as f64)),
            None => s.dispatch_mouse_event_in_frame(&path, node, event_type, at, button, 0, detail),
        })
    }

    /// Scroll the scroll container `node` (an `overflow: auto|scroll` box
    /// listed in `PageInfo::scrollers`) by (`dx`, `dy`) px, clamped to its
    /// scrollable range. Returns whether its offset changed (E82). The range
    /// is the last `render`'s: `false` before any render or for a non-scroller.
    pub fn scroll_by(&mut self, node: NodeId, dx: f32, dy: f32) -> bool {
        // E99-M5: a scroller inside a frame, or (the `<iframe>` element) the
        // frame's document itself.
        let framed = frames::with(self, node, |p, n| p.scroll_by(n, dx, dy));
        if let Some((path, n, _)) = frames::realm(self, node, ((0.0, 0.0), 0.0)).filter(|_| framed == Some(true)) {
            let init = starfish_js::EventInit { no_bubble: true, ..Default::default() }; // E226-M3
            self.dispatch(|s| s.dispatch_event_in_frame(&path, n, "scroll", init));
        }
        if let Some(moved) = framed.or_else(|| frames::scroll(self, node, dy)) {
            return moved;
        }
        let Some(&[x_range, y_range]) = self.scroll_range.borrow().get(&node) else {
            return false;
        };
        // The stored offset may exceed the range (scripts set it unclamped).
        let (x, y) = self.doc.scroll_offset(node);
        let from = (x.clamp(x_range.0, x_range.1), y.clamp(y_range.0, y_range.1));
        let to = ((from.0 + dx).clamp(x_range.0, x_range.1), (from.1 + dy).clamp(y_range.0, y_range.1));
        // `set_scroll_offset` bumps `mutation_version`, so `mutate` re-syncs.
        let moved = to != from && self.mutate(|doc| {
            doc.leave_snapped(node, from); // E226-M3
            doc.scrolled_by(node, to.0 - from.0, to.1 - from.1); // E225-M2
            doc.set_scroll_offset(node, to.0, to.1)
        });
        if moved {
            // E105-M3b
            let init = starfish_js::EventInit { no_bubble: true, ..Default::default() };
            self.dispatch(|s| s.dispatch_event_init(node, "scroll", init));
        }
        moved
    }

    /// E177-M2: the user is done scrolling `node` (E226-M3: `None`: the window); `onward`: by
    /// keys, which do not snap back.
    pub fn scroll_ended(&mut self, node: Option<NodeId>, onward: bool) {
        // In the frame's realm, as `dispatch_pointing` does.
        if let Some((path, n, _)) = node.and_then(|n| frames::realm(self, n, ((0.0, 0.0), 0.0))) {
            self.dispatch(|s| s.scroll_ended(&path, Some(n), onward));
        } else if node.and_then(|node| frames::with(self, node, |p, n| p.scroll_ended(Some(n), onward))).is_none() {
            self.dispatch(|s| s.scroll_ended(&[], node, onward));
        }
    }

    /// E226-M3: a finger scrolls the window, until `scroll_ended`.
    pub fn hold_page(&mut self) {
        self.dispatch(|s| s.hold_page());
    }

    /// Drain what the page's scripts asked the shell to do (navigate, reload,
    /// go through history, move focus) since the last call (E81-M1).
    pub fn take_requests(&mut self) -> Vec<HostRequest> {
        let mut out = self
            .session
            .as_mut()
            .map(|s| s.take_requests())
            .unwrap_or_default();
        // E114-M4: before what the click's listeners asked for.
        if let Some(n) = self.focus_request.take() {
            out.insert(0, HostRequest::Focus(Some(n)));
        }
        out
    }

    /// The request a form submission triggered at `node` makes: like
    /// [`Page::form_submission`] but also for `method=post` forms (E85).
    pub fn form_request(&self, node: NodeId) -> Option<Submission> {
        if let Some(found) = frames::peek(self, node, |p, n| p.form_request(n)) {
            return found; // E99-M5
        }
        // E99-M5: a sandbox without `allow-forms` submits nothing (HTML
        // §4.10.21.3 step 3: before the `submit` event).
        // shortcut: the host's submissions only — a script's `form.submit()`
        // is not gated; gate it where the script side submits.
        if self.doc.csp().is_some() && Csp::of(self.doc.csp()).sandboxed("allow-forms") {
            return None;
        }
        form_submission(&self.doc, &self.base, node, self.asker())
    }

    /// E153-M9: whether a click on `node`, or `enter` typed in it, submits or resets a form.
    pub fn submits(&self, node: NodeId, enter: bool) -> bool {
        if let Some(submits) = frames::peek(self, node, |p, n| Some(p.submits(n, enter))) {
            return submits.unwrap_or(false);
        }
        if self.doc.csp().is_some() && Csp::of(self.doc.csp()).sandboxed("allow-forms") {
            return false;
        }
        starfish_layout::submits(&self.doc, node, enter)
    }

    /// E99-M5: the user followed a link or submitted a form (`to`) at
    /// `node`. For an element of a frame that frame navigates — or, by the
    /// link's / form's `target`, the frame it is nested in; `_blank` goes
    /// nowhere — and this returns true. False when the window itself is to
    /// navigate: `target=_top` (unless a sandbox without
    /// `allow-top-navigation` forbids it), and always for an element of the
    /// page's own document.
    pub fn navigate_frame(&mut self, node: NodeId, to: &Submission) -> bool {
        // E143-M9: a link that only shows through where `node` was clicked is
        // another document's, and not followed.
        if to.asker.as_ref().is_some_and(|a| self.asker_at(node).as_ref() != Some(a)) {
            return true;
        }
        let framed = frames::node_of(self, node).is_some();
        if framed && !frames::may_navigate(self, node, to.asker.as_ref()) {
            return true; // E143-M9: nothing may navigate
        }
        framed && matches!(frames::navigate(self, node, to), frames::Nav::Done | frames::Nav::Realm(_))
    }

    /// E143-M9: the page's document, as one that asks for a navigation; `None`
    /// when no script of it could.
    fn asker(&self) -> Option<Asker> {
        match &self.session {
            Some(session) => session.asker(),
            None => self.framed_as.clone(),
        }
    }

    /// [`Page::asker`] of the document `node` is in.
    fn asker_at(&self, node: NodeId) -> Option<Asker> {
        frames::peek(self, node, |p, n| p.asker_at(n)).unwrap_or_else(|| self.asker())
    }

    /// E143-M6: run a `javascript:` URL the user or a script followed in the
    /// document `asker`. Whether the document changed.
    pub fn run_url(&mut self, url: &Url, asker: Option<&Asker>) -> bool {
        self.dispatch(|s| s.run_url(url, asker)).1
    }

    /// The user went back / forward to a same-document history entry (one
    /// made by `HostRequest::PushState`, or a fragment navigation): update
    /// `location` and `history.state` (`id` = the entry's state, `None` for
    /// an entry without one) and fire `popstate` (and `hashchange` when the
    /// fragment changed). Returns (unused, document changed) (E85).
    /// E153-M4: `new`: the user followed a link to a fragment, which made the entry.
    pub fn traverse(&mut self, url: &Url, id: Option<u32>, new: bool) -> (bool, bool) {
        self.dispatch(|s| s.traverse(url, id, new))
    }

    /// E233-M3: the page is left for another: its `beforeunload`, `pagehide` and `unload`.
    pub fn leave(&mut self) {
        self.dispatch(|s| s.leave());
    }

    /// The URL a form submission triggered at `node` loads: `node` is a submit
    /// button (click) or a single-line text control (Enter) inside a `<form>`
    /// with `method=get`. `None` when nothing would be submitted (E81).
    pub fn form_submission(&self, node: NodeId) -> Option<Url> {
        self.form_request(node).filter(|s| s.post.is_none()).map(|s| s.url)
    }

    /// The element a click on `node` focuses: the nearest self-or-ancestor
    /// link, form control or `[tabindex]` (E77-M1).
    pub fn focusable_ancestor(&self, node: NodeId) -> Option<NodeId> {
        if let Some(found) = frames::peek_node(self, node, |p, n| p.focusable_ancestor(n)) {
            return found; // E99-M5
        }
        // E194-M2: in the tree that is shown: around what a slot shows is its shadow tree.
        // What is edited gives the focus to its host, not to that tree.
        let edited = starfish_dom::editing::editing_host(&self.doc, node);
        let within = |n: NodeId| edited.is_none_or(|h| std::iter::successors(Some(n), |&n| self.doc.parent(n).filter(|&p| self.doc.tag_name(p).is_some())).any(|p| p == h));
        let mut past = edited.is_none();
        for n in std::iter::successors(Some(node), |&n| self.doc.flat_parent(n)) {
            past |= edited == Some(n);
            if !past && !within(n) {
                continue;
            }
            if self.doc.delegates_focus(n) {
                if self.doc.focus_in_shadow(n) {
                    return self.doc.interaction().focus; // it stays where it is
                }
                if let Some(inner) = self.focus_delegate(n, 0) {
                    return Some(inner);
                }
            } else if self.focusable(n) {
                return Some(n);
            }
        }
        None
    }

    /// E194-M2: the first element in the shadow tree of `host` that takes the focus (HTML
    /// "focus delegate").
    fn focus_delegate(&self, host: NodeId, depth: usize) -> Option<NodeId> {
        let mut stack = self.doc.shadow_root(host).filter(|_| depth < SCOPES).map(|r| self.doc.children(r))?;
        stack.reverse();
        let mut first = None;
        while let Some(n) = stack.pop() {
            let inner = if self.doc.delegates_focus(n) {
                self.focus_delegate(n, depth + 1)
            } else {
                Some(n).filter(|&n| self.focusable(n) && self.doc.input_kind(n) != Some("hidden") && self.is_displayed(n))
            };
            if inner.is_some() && self.doc.get_attribute(n, "autofocus").is_some() {
                return inner;
            }
            first = first.or(inner);
            stack.extend(self.doc.children(n).into_iter().rev());
        }
        first
    }

    /// `display: contents`, as a `<slot>` has when nobody says else.
    fn is_boxless(&self, n: NodeId) -> bool {
        let frame = self.frame.borrow();
        let style = frame.as_ref().and_then(|f| f.styled.get(n));
        style.map_or(self.doc.tag_name(n) == Some("slot"), |s| s.display == starfish_style::Display::Contents)
    }

    fn is_displayed(&self, n: NodeId) -> bool {
        let frame = self.frame.borrow();
        let Some(frame) = frame.as_ref() else { return true };
        let shown = |n: &NodeId| frame.styled.get(*n).is_none_or(|s| s.display != starfish_style::Display::None);
        std::iter::successors(Some(n), |&n| self.doc.flat_parent(n)).all(|n| shown(&n))
    }

    fn focusable(&self, n: NodeId) -> bool {
        let has = |a| self.doc.get_attribute(n, a).is_some();
        if self.doc.is_inert(n) {
            return false; // E108-M5
        }
        match self.doc.tag_name(n) {
            Some("a" | "area") => has("href"),
            Some("button" | "input" | "select" | "textarea") => !has("disabled"),
            // E156-M4: the summary of its details.
            Some("summary") if !has("tabindex") => self.doc.parent(n).is_some_and(|d| {
                let first = self.doc.children(d).into_iter().find(|&c| self.doc.tag_name(c) == Some("summary"));
                self.doc.tag_name(d) == Some("details") && first == Some(n)
            }),
            // E101-M4: an editing host takes the focus (and so the keys).
            Some(_) => {
                has("tabindex") || starfish_dom::editing::editing_host(&self.doc, n) == Some(n)
            }
            None => false,
        }
    }

    /// The element Tab (or Shift+Tab when `reverse`) moves focus to from `current`
    /// (None = nothing focused → first / last), wrapping around; None when the page has
    /// none (E78-M2).
    // shortcut: unrendered (`display:none`) elements are not skipped here: the shell
    // skips those.
    pub fn next_focusable(&self, current: Option<NodeId>, reverse: bool) -> Option<NodeId> {
        let mut order = Vec::new();
        let holders = std::iter::successors(current, |&n| self.doc.flat_parent(n)).collect();
        self.tab_order(vec![self.doc.root()], current, &holders, (0, reverse), &mut order);
        if reverse {
            order.reverse();
        }
        let at = current.and_then(|c| order.iter().position(|&n| n == c));
        order.get(at.map_or(0, |i| (i + 1) % order.len())).copied()
    }

    /// E194-M1: what the Tab key goes to in `roots`, by `tabindex`, then in tree order. A
    /// shadow tree and what a slot shows have an order of their own, at the place of the
    /// host or the slot (HTML "focus navigation scope"). `current` is in it whatever its
    /// `tabindex`, and so is what is next to it in the scopes it is in (`holders`).
    fn tab_order(&self, roots: Vec<NodeId>, current: Option<NodeId>, holders: &HashSet<NodeId>, (depth, reverse): (usize, bool), out: &mut Vec<NodeId>) {
        let doc = &self.doc;
        // (`tabindex`, the element, whether it is a stop, what is in its scope)
        let mut items: Vec<(i32, NodeId, bool, Vec<NodeId>)> = Vec::new();
        // Tree pre-order, not arena order: scripts may append or move nodes.
        let mut stack = roots;
        stack.reverse();
        while let Some(n) = stack.pop() {
            let index = doc.get_attribute(n, "tabindex").and_then(|t| t.trim().parse::<i32>().ok()).unwrap_or(0);
            let reached = index >= 0 && !self.is_boxless(n) && doc.input_kind(n) != Some("hidden") && self.focusable(n) && !doc.delegates_focus(n);
            let stop = current == Some(n) || reached && self.radio_stop(n);
            let scope = match doc.shadow_root(n) {
                Some(root) => Some(doc.children(root)),
                None if doc.tag_name(n) == Some("slot") && doc.enclosing_shadow_root(n).is_some() => {
                    let assigned = doc.slot_assigned_nodes(n);
                    Some(if assigned.is_empty() { doc.children(n) } else { assigned })
                }
                None => None,
            };
            let own = scope.is_some();
            let scope = scope.filter(|_| depth < SCOPES && (index >= 0 || holders.contains(&n))).unwrap_or_default();
            if stop || !scope.is_empty() {
                items.push((index, n, stop, scope));
            }
            if !own {
                stack.extend(doc.children(n).into_iter().rev());
            }
        }
        // Where the focus is with a negative one: next to what comes next in the tree.
        let held = items.iter().position(|i| i.0 < 0).map(|k| (k, items.remove(k)));
        let beside = held.as_ref().and_then(|(k, _)| items.get(if reverse { k.checked_sub(1)? } else { *k })).map(|i| i.1);
        items.sort_by_key(|i| if i.0 > 0 { i.0 as u32 } else { u32::MAX });
        if let Some((_, held)) = held {
            let at = items.iter().position(|i| Some(i.1) == beside).map(|i| i + reverse as usize);
            items.insert(at.unwrap_or(if reverse { 0 } else { items.len() }), held);
        }
        for (_, n, stop, scope) in items {
            if stop {
                out.push(n);
            }
            self.tab_order(scope, current, holders, (depth + 1, reverse), out);
        }
    }

    /// E114-M4: whether `n` is a Tab stop as a radio (anything else is): a
    /// radio group is one, its checked focusable radio, else its first
    /// focusable one — both ways, as Chrome does.
    // shortcut: each radio walks the tree for its group, so Tab costs radios ×
    // nodes; group them once per call when a page with many radios lags.
    fn radio_stop(&self, n: NodeId) -> bool {
        if self.doc.input_kind(n) != Some("radio") {
            return true;
        }
        let group: Vec<NodeId> = self
            .doc
            .radio_group(n)
            .into_iter()
            .filter(|&r| self.focusable(r))
            .collect();
        let stop = group
            .iter()
            .find(|&&r| self.doc.checkedness(r))
            .or(group.first());
        stop == Some(&n)
    }

    /// See [`Document::fragment_target`].
    pub fn fragment_target(&self, fragment: &str) -> Option<NodeId> {
        self.doc.fragment_target(fragment)
    }

    /// Style → layout → paint at this viewport width and animation clock. No
    /// parsing, no script execution, no font fetching; each image is fetched and
    /// decoded by the first render that needs it (E77-M4).
    // shortcut: decoded images (and failed fetches) are kept for the page's
    // lifetime — evict / retry if long-lived pages with many responsive
    // candidates show up in memory profiles.
    pub fn render(&self, viewport_width: f32, at_seconds: f32) -> (Pixmap, PageInfo) {
        self.render_rows(viewport_width, at_seconds, None)
    }

    /// E96-M3: `render`, rasterising only the pixel `rows` (`None` = all):
    /// the pixmap is still page-sized, those rows hold the bytes `render`
    /// gives them and the other rows are transparent (see `rasterize_rows`).
    pub fn render_rows(
        &self,
        viewport_width: f32,
        at_seconds: f32,
        rows: Option<std::ops::Range<u32>>,
    ) -> (Pixmap, PageInfo) {
        // E103-M1: from scratch — only `render_changed*` builds on a frame.
        self.stale.take();
        let (styled, vp) = self.styles(viewport_width, at_seconds);
        let none = paint_only::Reuse::default(); // E103-M5
        let (pixmap, info) = self.render_styled(styled, vp, viewport_width, at_seconds, rows, none);
        (pixmap.expect("no pixmap to patch"), info)
    }

    /// E96-M3: other `rows` of the last render, from its kept display list
    /// (no style / layout); `None` before the first render.
    pub fn raster_rows(&self, rows: std::ops::Range<u32>) -> Option<Pixmap> {
        let list = self.list.borrow();
        let (cmds, width, height) = list.as_ref()?;
        let base = &self.base;
        let loader = &guarded(&self.doc, base, &*self.loader, "img-src"); // E145-M3
        let images = ImageStore::with_cache(base.clone(), loader, self.images.take());
        let canvas = self.canvas();
        self.kept.borrow_mut().band = rows.clone(); // E103-M5: the caller's pixmap now
        let pixmap = rasterize_rows_on(canvas, cmds, *width, *height, rows, &self.fonts, &images);
        self.images.replace(images.into_cache());
        Some(pixmap)
    }

    /// E99-M2: what is under the document: white for a page, transparent for a
    /// child frame — the embedding page shows through — unless its canvas has
    /// a background (E108-M4: in the display list). E149-M5: of the colour scheme of the
    /// root, also in a frame whose element has the other one (CSS Color Adjust 1 §2.5).
    fn canvas(&self) -> tiny_skia::Color {
        let dark = self.dark.0.get();
        // (An empty frame is of neither.)
        let blank = self.chain.last().is_some_and(|url| url.as_str() == "about:blank");
        if self.chain.len() > 1 && (blank || dark == self.dark.1.get()) {
            return tiny_skia::Color::TRANSPARENT;
        }
        match starfish_css::dark_system_color("canvas").filter(|_| dark) {
            Some(c) => tiny_skia::Color::from_rgba8(c.r, c.g, c.b, c.a),
            None => tiny_skia::Color::WHITE,
        }
    }

    /// E92-M4: like `render`, but `None` when the last frame `render` /
    /// `render_changed` produced would come out the same — same DOM content
    /// (`sync` drops the frame), width, caret, focus and styles (the clock and
    /// animations act only through them; images are fetched once per page) —
    /// so the caller keeps the pixels it has, skipping layout and paint.
    pub fn render_changed(
        &self,
        viewport_width: f32,
        at_seconds: f32,
    ) -> Option<(Pixmap, PageInfo)> {
        self.render_changed_rows(viewport_width, at_seconds, None)
    }

    /// E96-M3: `render_changed`, rasterising only `rows` (see `render_rows`).
    pub fn render_changed_rows(
        &self,
        viewport_width: f32,
        at_seconds: f32,
        rows: Option<std::ops::Range<u32>>,
    ) -> Option<(Pixmap, PageInfo)> {
        let (pixmap, info) = self.render_changed_from(viewport_width, at_seconds, rows, None)?;
        Some((pixmap.expect("no pixmap to patch"), info))
    }

    /// E103-M5: `render_changed_rows` for a caller that still holds, as
    /// `have`, the pixmap this page returned last (from a render with the
    /// same `rows`, from `raster_rows(rows)` or from this call) untouched:
    /// when the frame differs from it only in some rows, only those are
    /// rastered, into `have`; otherwise `have` is replaced. `None`: the
    /// frame is the one `have` shows.
    pub fn render_changed_into(
        &self,
        viewport_width: f32,
        at_seconds: f32,
        rows: Option<std::ops::Range<u32>>,
        have: &mut Pixmap,
    ) -> Option<PageInfo> {
        let (pixmap, info) =
            self.render_changed_from(viewport_width, at_seconds, rows, Some(&mut *have))?;
        if let Some(pixmap) = pixmap {
            *have = pixmap;
        }
        Some(info)
    }

    /// E103-M5: the body of `render_changed_rows`; the pixmap is `None` when
    /// the frame was painted into `have`.
    fn render_changed_from(
        &self,
        viewport_width: f32,
        at_seconds: f32,
        rows: Option<std::ops::Range<u32>>,
        have: Option<&mut Pixmap>,
    ) -> Option<(Option<Pixmap>, PageInfo)> {
        // E95-M2: only the interaction state changed → restyle what it reaches.
        let vp = Viewport::new(viewport_width, self.prefs);
        starfish_layout::set_font_units(self.fonts.clone()); // E108-M4
        match self.restyle_frame(viewport_width, at_seconds, vp) {
            // E108-M8: the same styles and layout, in a window further down.
            Some(None) if self.scrolled() => {
                let f = self.frame.take().expect("it is current");
                let damage = (!f.containers && f.smil.is_none()).then(paint_only::Damage::none);
                let reuse = paint_only::Reuse { damage, have };
                return Some(self.render_styled(f.styled, vp, viewport_width, at_seconds, rows, reuse));
            }
            Some(None) if !frames::changed(self, at_seconds) => return None,
            Some(None) => {} // E99-M2: a child frame's pixels changed
            Some(Some((styled, damage))) => {
                let reuse = paint_only::Reuse { damage, have }; // E103-M5
                let (width, at) = (viewport_width, at_seconds);
                return Some(self.render_styled(styled, vp, width, at, rows, reuse));
            }
            None => {}
        }
        // E103-M2: after a mutation, from the styles of the frame before.
        let (styled, vp) = match self.restyle_stale(viewport_width, at_seconds, vp) {
            Some(styled) => (styled, vp),
            None => self.styles(viewport_width, at_seconds),
        };
        let focus = self.doc.interaction().focus;
        if let Some(f) = &mut *self.frame.borrow_mut() {
            // E100-M3: and the same SMIL values.
            let smil = |s: &Option<std::rc::Rc<SmilFrame>>| s.as_ref().map(|s| s.values.clone());
            if (f.width, f.interaction.focus) == (viewport_width, focus)
                && f.styled == styled
                && smil(&f.smil) == smil(&self.smil(at_seconds))
                && !self.scrolled() // E108-M8
                && !frames::changed(self, at_seconds) // E99-M2
            {
                f.at_seconds = at_seconds; // E139-M24
                f.changes = self.session.as_ref().map_or(0, |s| s.animation_changes());
                return None;
            }
        }
        // E103-M6: `restyle_mutation`'s changes (`restyle_stale`), when no
        // changed node touches a box; else the damage is worked out from
        // the stale frame.
        let paint = self.stale.borrow_mut().as_mut().and_then(|s| s.paint.take());
        let damage = paint.filter(|_| !self.kept.borrow().boxes);
        let reuse = paint_only::Reuse { damage, have };
        Some(self.render_styled(styled, vp, viewport_width, at_seconds, rows, reuse))
    }

    /// E95-M2: when the kept frame differs from this render's inputs only in
    /// the interaction state, update its styles with `restyle_interaction`:
    /// `Some(None)` — the frame is still current; `Some(Some(styles))` — they
    /// changed (the frame is taken: render them); `None` — style in full.
    /// E103-M5: with the styles, what changed in them — `None` when the
    /// frame's layout is not the layout of its styles.
    fn restyle_frame(
        &self,
        width: f32,
        at_seconds: f32,
        vp: Viewport,
    ) -> Option<Option<(StyledTree, Option<paint_only::Damage>)>> {
        let mut kept = self.frame.borrow_mut();
        let f = kept.as_mut()?;
        // E139-M10: scripts' effects are sampled again, on what they animate.
        let scripted = self.scripted() && f.smil.is_none();
        let effects = scripted.then(|| self.script_effects(at_seconds));
        let clock = effects.is_some() || f.is_static || f.at_seconds == at_seconds;
        if effects.is_some() && f.styled.fixed() {
            return None;
        }
        if !clock || f.width != width || f.version != self.doc.mutation_version() {
            return None;
        }
        let now = self.doc.interaction();
        // The caret (`PageInfo::caret`) follows the focus (E101-M3: and the
        // text selection, which is part of the document's version).
        let same_caret = f.interaction.focus == now.focus;
        let plain = !f.containers && f.smil.is_none(); // E103-M5
        let mut changes = starfish_style::Changes::default();
        if f.interaction != now {
            // The transition starts `styles` would sample from, if computed.
            let from = self
                .from_styles
                .borrow()
                .clone()
                .filter(|(w, _)| *w == width);
            let smil = self.smil(at_seconds); // E100-M3: the frame's document
            let doc = smil
                .as_ref()
                .and_then(|s| s.doc.as_ref())
                .unwrap_or(&self.doc);
            let (author, old) = (&self.author, f.interaction);
            let from = from.as_ref().map(|(_, t)| &**t);
            let styled = &mut f.styled;
            let at = (!self.scripted()).then_some(at_seconds); // E139-M1
            changes.extend(styled.take_off().unwrap_or_default());
            let run = starfish_style::restyle_interaction(doc, author, vp, styled, old, at, from);
            let Some(changed) = run else {
                if effects.is_some() {
                    *kept = None; // these are not its styles any more
                }
                return None;
            };
            changes.extend(changed);
            f.interaction = now;
        }
        if let Some(e) = &effects {
            let tree = &mut f.styled;
            let was = starfish_style::apply_overrides(&self.doc, &self.author, tree, e, vp);
            changes.extend(was.unwrap_or_default());
            self.overridden.set(!e.effects.is_empty());
        }
        if effects.is_some() || !changes.is_empty() {
            let is_static = f.styled.is_static() && f.smil.is_none(); // E100-M3
            (f.at_seconds, f.is_static) = (at_seconds, is_static);
            f.changes = self.session.as_ref().map_or(0, |s| s.animation_changes());
            let restyled = changes.damage(&f.styled);
            if !restyled.is_empty() {
                // E103-M5: the damage of the elements it cascaded again.
                let damage = plain.then(|| paint_only::Damage::from(&changes, &f.styled));
                let mut f = kept.take()?;
                let styled = std::mem::take(&mut f.styled);
                if effects.is_some() {
                    // Another layout starts from this one (as `restyle_stale`'s).
                    let mut stale = Stale::of(f);
                    stale.damage = Some(restyled);
                    self.stale.replace(Some(stale));
                }
                return Some(Some((styled, damage)));
            }
        }
        if same_caret {
            return Some(None);
        }
        Some(kept.take().map(|f| (f.styled, plain.then(paint_only::Damage::none))))
    }

    /// E105-M5: the document and its computed styles, as of the last frame
    /// when nothing changed since; `width` is for a page without one.
    pub fn with_styles<R>(&self, width: f32, f: impl FnOnce(&Document, &StyledTree) -> R) -> R {
        let (mut width, mut at_seconds) = (width, 0.0);
        if let Some(frame) = &*self.frame.borrow() {
            if frame.version == self.doc.mutation_version() {
                return f(&self.doc, &frame.styled);
            }
            (width, at_seconds) = (frame.width, frame.at_seconds);
        }
        let overridden = self.overridden.get();
        let (styled, _) = self.styles(width, at_seconds);
        self.overridden.set(overridden); // about the last frame
        f(&self.doc, &styled)
    }

    /// E152-M3: see the function.
    fn load_fonts(&self) -> bool {
        load_fonts(&self.fonts, &self.doc, &self.base, &*self.loader)
    }

    /// The render viewport and the styled tree for it, with animations and
    /// transitions sampled at `at_seconds`.
    fn styles(&self, viewport_width: f32, at_seconds: f32) -> (StyledTree, Viewport) {
        let smil = self.smil(at_seconds); // E100-M3: the frame's document
        let doc = smil
            .as_ref()
            .and_then(|s| s.doc.as_ref())
            .unwrap_or(&self.doc);
        let author = &self.author;
        let mut clock = frame_clock(); // E103-M1
        starfish_layout::set_font_units(self.fonts.clone()); // E108-M4
        // E13-M3: thread the real render viewport so @media + vw/vh resolve against
        // it (width = viewport_width, height via the deterministic 4:3 ratio).
        // E15-M2: build the render viewport ONCE and share it with decode_images +
        // layout, so responsive <img> selection picks the same url in both (decode ==
        // blit). Styling already used this same viewport for @media + vw/vh.
        let vp = Viewport::new(viewport_width, self.prefs);
        // E108-M3: only the clock moved → sample the same styles again.
        let key = (viewport_width, doc.mutation_version(), doc.interaction());
        let own = std::ptr::eq(doc, &self.doc);
        let kept = self.base_styles.borrow();
        let mut styled = match &*kept {
            Some((k, tree)) if own && *k == key => tree.clone(),
            _ => {
                drop(kept);
                let mut tree = style_tree_vp(doc, author, vp);
                if self.load_fonts() {
                    tree = style_tree_vp(doc, author, vp); // E152-M3: `ch` is another length
                }
                let animated = own && (!tree.is_static() || self.overridden.get());
                *self.base_styles.borrow_mut() = animated.then(|| (key, tree.clone()));
                tree
            }
        };
        // E17-M1: sample CSS animations onto a static frame. Gated so a non-animated
        // page at the default clock skips the pass entirely (byte-identical render).
        // E139-M1: of a page whose scripts do not have them.
        let css = !self.scripted();
        if css && (at_seconds != 0.0 || author.iter().any(|s| !s.keyframes.is_empty()) || styled.has_shadow_keyframes()) {
            starfish_style::apply_animations(doc, author, &mut styled, at_seconds, vp);
        }
        // E17-M3: sample one-shot CSS transitions (from the pre-script style to the
        // post-script style). Gated on any element actually having a transition, so
        // non-transition pages skip the second cascade → byte-identical render.
        if css && styled.has_transitions() {
            let from_tree = self.from_styles(viewport_width, vp);
            starfish_style::apply_transitions(doc, &from_tree, &mut styled, at_seconds, vp);
        }
        // E100-M1; E103-M2: whether any was sampled.
        self.overridden.set(self.apply_overrides(&mut styled, at_seconds, vp));
        lap(&mut clock, "style");
        (styled, vp)
    }

    /// E100-M4: the effects of the animations the page's scripts have.
    fn script_effects(&self, at_seconds: f32) -> starfish_style::AnimationOverrides {
        match &self.session {
            Some(session) => session.animation_overrides(at_seconds),
            None => self.animations.overrides(at_seconds),
        }
    }

    /// E139-M16: the scripts' animations look otherwise at `at_seconds` than in
    /// the last frame. E139-M24: one that is over, stands still or is of an
    /// element that is not rendered does not.
    pub fn animating(&self, at_seconds: f32) -> bool {
        let frame = self.frame.borrow();
        self.scripted()
            && match (&self.session, &*frame) {
                (Some(session), Some(f)) => {
                    f.changes != session.animation_changes()
                        || self.moves(&f.styled, f.at_seconds, at_seconds)
                }
                _ => true,
            }
    }

    /// Whether what animates in `styled` is another at `to` than at `from`.
    fn moves(&self, styled: &StyledTree, from: f32, to: f32) -> bool {
        let Some(session) = self.session.as_ref().filter(|_| self.scripted()) else {
            return true;
        };
        let moving = session.animations_moving(from, to);
        moving.into_iter().any(|(id, shows)| styled.rendered(&self.doc, id, shows))
    }

    /// E139-M1: the time to take the picture of a test page at (seconds).
    pub fn shown_at(&self) -> f32 {
        self.animations.shown_at()
    }

    /// E139-M1: scripts have the CSS animations and transitions as well: they
    /// come with `script_effects`.
    fn scripted(&self) -> bool {
        match &self.session {
            Some(session) => session.has_animations(),
            None => self.animations.css(),
        }
    }

    /// E100-M1: sample the animation effects scripts (E100-M4) and SMIL
    /// (E100-M3) put on CSS properties at `at_seconds`, after CSS animations
    /// and transitions.
    // E103-M2: returns whether there was any.
    fn apply_overrides(&self, styled: &mut StyledTree, at_seconds: f32, vp: Viewport) -> bool {
        // E100-M3: SMIL values of CSS properties, each a one-keyframe effect,
        // below the scripts' effects (a later effect wins).
        let mut overrides = starfish_style::AnimationOverrides::default();
        for s in self
            .smil(at_seconds)
            .iter()
            .flat_map(|f| &f.values)
            .filter(|s| s.css)
        {
            let effect = starfish_style::OverrideEffect {
                property: s.name.clone(),
                from: starfish_style::End { value: Some(s.value.clone()), ..Default::default() },
                ..Default::default()
            };
            overrides.effects.entry(s.target).or_default().push(effect);
        }
        let scripted = self.script_effects(at_seconds);
        overrides.css = scripted.css; // E139-M1
        for (id, mut effects) in scripted.effects {
            overrides
                .effects
                .entry(id)
                .or_default()
                .append(&mut effects);
        }
        starfish_style::apply_overrides(&self.doc, &self.author, styled, &overrides, vp);
        !overrides.effects.is_empty()
    }

    /// E100-M3: the SMIL sample at `at_seconds`, `None` when the document has
    /// no animation element (then nothing is cloned or sampled again until
    /// the document changes). Kept per document version and clock, so
    /// `styles` and `render_styled` share one copy of the document.
    // shortcut: a page with an animation element stays animated (repainted
    // every window frame) after its animations end; stop at the last
    // interval's end if idle SMIL pages show up in profiles.
    fn smil(&self, at_seconds: f32) -> Option<std::rc::Rc<SmilFrame>> {
        let version = self.doc.mutation_version();
        if let Some((v, at, frame)) = &*self.smil.borrow() {
            if *v == version && (frame.is_none() || *at == at_seconds) {
                return frame.clone();
            }
        }
        // E117-M1: the document time scripts may have paused or sought.
        let time = self.doc.smil_time(at_seconds as f64) as f32;
        let frame = smil::sample(&self.doc, time).map(|values| {
            let doc = (!values.is_empty()).then(|| {
                let mut doc = self.doc.clone();
                smil::apply(&mut doc, &values);
                doc
            });
            std::rc::Rc::new(SmilFrame { values, doc })
        });
        self.smil
            .replace(Some((version, at_seconds, frame.clone())));
        frame
    }

    /// E94-M5: `style_tree_vp(pre_doc, author, vp)`, kept across renders at
    /// the same width (`vp` is built from the width and the fixed `prefs`).
    fn from_styles(&self, viewport_width: f32, vp: Viewport) -> std::rc::Rc<StyledTree> {
        let mut cached = self.from_styles.borrow_mut();
        if let Some((w, tree)) = &*cached {
            if *w == viewport_width {
                return tree.clone();
            }
        }
        let tree = std::rc::Rc::new(style_tree_vp(&self.pre_doc, &self.author, vp));
        *cached = Some((viewport_width, tree.clone()));
        tree
    }

    /// Layout + paint from `styled` (see `styles`); keeps the frame's inputs
    /// for `render_changed`. E96-M3: rasterises `rows` (`None` = all).
    fn render_styled(
        &self,
        mut styled: StyledTree,
        vp: Viewport,
        viewport_width: f32,
        at_seconds: f32,
        rows: Option<std::ops::Range<u32>>,
        reuse: paint_only::Reuse<'_>, // E103-M5
    ) -> (Option<Pixmap>, PageInfo) {
        let smil = self.smil(at_seconds); // E100-M3: the frame's document
        let doc = smil
            .as_ref()
            .and_then(|s| s.doc.as_ref())
            .unwrap_or(&self.doc);
        let (author, fonts) = (&self.author, &*self.fonts);
        let (base, loader) = (&self.base, &*self.loader);
        self.full_renders.set(self.full_renders.get() + 1);
        let mut first_styled = None;

        // ImageStore resolves <img src> against `base` and fetches via `loader`.
        // E77-M4: it starts from (and hands back) the page's decoded images.
        let mut clock = frame_clock(); // E103-M1
        let guard = guarded(&self.doc, base, loader, "img-src"); // E145-M3
        let mut images = ImageStore::with_cache(base.clone(), &guard, self.images.take());

        // E95-M2: of the frame's `styled`; E100-M3: SMIL animates any page
        // with an animation element.
        let is_static = styled.is_static() && smil.is_none();
        // E103-M1: start from the frame `sync` retired, when its layout still
        // describes this document but for the noted changes: same width and
        // sheets, no SMIL copy of the document, no container-query restyle
        // (whose layout is not the one of the kept styles).
        let stale = self.stale.take().filter(|s| {
            let plain = smil.is_none() && s.frame.smil.is_none() && !s.frame.containers;
            plain && !s.sheets && s.frame.width == viewport_width
        });
        // E103-M5: a paint-only frame — no changed node touches a box and no
        // style changed by more than `Repaint` — keeps the frame's layout.
        let paint_only::Reuse { damage, mut have } = reuse;
        let mut kept = self.kept.take();
        // shortcut: until E103-M2 hands over the damage of its incremental
        // restyle, a mutation frame compares the whole trees (6 ms on
        // Wikipedia) only when no node changed; the tests of this crate also
        // when the changed nodes are style-only.
        let paint = damage.or_else(|| {
            // E103-M6: not when `restyle_mutation` took the frame's tree.
            let diff = |s: &&Stale| {
                !kept.boxes && s.damage.is_none() && (s.nodes.is_empty() || cfg!(test))
            };
            let s = stale.as_ref().filter(diff)?;
            let nodes = styled.damage_since(&s.frame.styled).into_iter().map(|d| d.0);
            Some(paint_only::Damage::of(&styled, &s.frame.styled, nodes))
        });
        let paint = paint.filter(|d| {
            d.worst <= starfish_style::RestyleDamage::Repaint
                && smil.is_none()
                && !kept.anchors
                && kept.info.is_some()
                && self.geometry.borrow().is_some()
        });
        // E103-M6: only with `restyle_mutation`'s damage — comparing the
        // trees costs more than the layout it saves.
        let partial = |s: &Stale| starfish_layout::INCREMENTAL && paint.is_none() && (s.damage.is_some() || kept.anchors);
        let mut stale = stale.filter(partial);
        let shown = self.prefs.height.unwrap_or(f32::INFINITY);
        let view = Rect { x: self.left.get(), y: self.scroll, width: viewport_width, height: shown };
        doc.window_scroll.set((self.left.get(), self.scroll));
        doc.see_through.set(self.chain.len() > 1); // E234-M4
        let root = if let Some(paint) = &paint {
            if paint.images {
                decode_images(doc, &styled, vp, &mut images);
            }
            transition::decode(doc, &mut images);
            lap(&mut clock, "images (paint-only)");
            self.geometry.take().expect("checked above").into_root()
        } else {
        decode_images(doc, &styled, vp, &mut images);
        transition::decode(doc, &mut images);
        lap(&mut clock, "images");
        // E103-M2: `restyle_mutation`'s damage, when it made `styled`.
        let damage = stale.as_mut().map(|s| {
            let found = s.damage.take();
            found.unwrap_or_else(|| styled.damage_since(&s.frame.styled))
        });
        let prev = stale.as_ref().and_then(|_| self.geometry.take());
        // E146-M3
        let nodes: Vec<NodeId> = stale.iter().flat_map(|s| &s.was)
            .filter_map(|(&n, old)| starfish_layout::damaged_node(doc, n, old.as_ref()))
            .collect();
        let damage = stale.as_ref().zip(damage.as_ref())
            .map(|(_, styles)| starfish_layout::LayoutDamage { nodes: &nodes, styles });
        let prev = prev.map(selection::Geometry::into_root);
        let measurer = FontMeasurer(fonts);
        if prev.is_none() {
            starfish_layout::want_fonts(doc, &styled, fonts); // E152-M3
            self.load_fonts();
        }
        let mut root =
            starfish_layout::relayout(prev, damage, doc, &styled, viewport_width, &measurer, &images);
        // E152-M3: with the fonts its text needs, and then what these do not have.
        while self.load_fonts() {
            root = layout(doc, &styled, viewport_width, &measurer, &images);
        }

        // E25-M1 container queries: styles for the measured sizes of the query containers,
        // laid out again. E204-M1: until these are what they were measured with, one more
        // time for each container in another.
        lap(&mut clock, "layout");
        for pass in 0..starfish_layout::MOST_CONTAINER_PASSES {
            // E225-M1: and for how they are scrolled.
            let scrolled = |b: &LayoutBox| display::scroll_offset_of(b, &styled, doc).unwrap_or_default();
            let now = starfish_layout::containers(&mut root, &styled, doc, view, &scrolled, pass);
            if !styled.asks_for(&now) {
                break;
            }
            let restyled = style_tree_containers(doc, author, vp, now);
            let was = std::mem::replace(&mut styled, restyled);
            first_styled.get_or_insert(was);
            let css = !self.scripted(); // E139-M1
            if css && (at_seconds != 0.0 || author.iter().any(|s| !s.keyframes.is_empty()) || styled.has_shadow_keyframes()) {
                starfish_style::apply_animations(doc, author, &mut styled, at_seconds, vp);
            }
            if css && styled.has_transitions() {
                let from_tree = self.from_styles(viewport_width, vp);
                starfish_style::apply_transitions(doc, &from_tree, &mut styled, at_seconds, vp);
            }
            self.apply_overrides(&mut styled, at_seconds, vp); // E100-M1
            decode_images(doc, &styled, vp, &mut images);
            loop {
                root = layout(doc, &styled, viewport_width, &FontMeasurer(fonts), &images);
                if !self.load_fonts() {
                    break;
                }
            }
        }
        root
        }; // E103-M5: the end of the layout a paint-only frame skips

        // E108-M8
        let mut root = root;
        let anchors = root.follows_scroll();
        if starfish_style::anchor::seen() && !self.scripted() {
            starfish_layout::anchor::remember(&root, &styled, doc); // E227-M5
        }
        let scrolled = |b: &LayoutBox| display::scroll_offset_of(b, &styled, doc).unwrap_or_default();
        let follows = starfish_layout::pin(&mut root, &styled, view, &scrolled);

        // E99-M2: load / render the child frames for their boxes; their
        // pixels reach the display list through `images`.
        let mut boxes = Vec::new();
        // E103-M5: the kept layout has the boxes the frame before found.
        if paint.is_none() || kept.framed {
            frames::iframe_boxes(&root, doc, &mut boxes);
        }
        let framed = !boxes.is_empty() || !self.children.borrow().is_empty();
        let frames_animated =
            framed && frames::render_children(self, doc, &styled, &boxes, at_seconds, &mut images);

        self.dark.0.set(styled.get(root.style.node()).is_some_and(|s| s.dark)); // E149-M5
        let width = clamp_dimension(viewport_width);
        // E108-M4: the canvas covers the page and the window (`prefs.height`).
        let window = self.prefs.height.unwrap_or(0.0);
        let extent = starfish_layout::page_extent(&root, &styled, doc, (viewport_width, window));
        // E208-M2: and what a script scrolled to in an `overflow: hidden` page.
        let seen = match self.scroll > 0.0 {
            true => root.page_extent(&styled, (viewport_width, window)).1.min(self.scroll + window),
            false => 0.0,
        };
        let height = clamp_dimension(extent.1.max(seen));

        let mut info = PageInfo {
            title: document_title(doc),
            links: Vec::new(),
            askers: Vec::new(),
            // E100-M4: `!is_static` adds script animation effects.
            // E139-M1: the scripts' are done when none has an effect.
            animated: !self.scripted()
                && (author.iter().any(|s| !s.keyframes.is_empty()) || styled.has_shadow_keyframes() || styled.has_transitions())
                || !is_static && self.moves(&styled, at_seconds, at_seconds + 0.001)
                || smil.is_some() // E100-M3
                || frames_animated, // E99-M2
            anchors: Vec::new(),
            hit: Vec::new(),
            svgs: Vec::new(),
            scrollers: Vec::new(),
            caret: None,
            width: extent.0,
        };
        let focus = doc.interaction().focus;
        // E103-M5: the lists hold when nothing they are read from changed
        // (see `paint_only`); the caret follows the control's text selection.
        let lists = paint.as_ref().is_some_and(|d| d.lists)
            && !framed
            && kept.focus == focus
            && kept.scrolls == *doc.scroll_offsets()
            && kept.left == self.left.get()
            && (kept.scroll == self.scroll || !follows);
        if lists {
            let was = kept.info.take().expect("a paint-only frame has one");
            (info.links, info.anchors) = (was.links, was.anchors);
            info.askers = was.askers;
            (info.hit, info.svgs, info.scrollers) = (was.hit, was.svgs, was.scrollers);
            let mut control = self.caret_box.take();
            if let Some((n, cb, sp, style)) = &mut control {
                if let Some(now) = styled.get(*n) {
                    *style = now.clone();
                }
                info.caret = caret_rect(doc, style, fonts, *n, *cb, *sp);
            }
            self.caret_box.replace(control);
        } else {
        let (mut hit, scrollers, range) = (Vec::new(), Vec::new(), HashMap::new());
        // E108-M5: a point no box takes is the root element's, or behind a
        // modal dialog, where it is inert, the document's.
        let html = doc.children(doc.root()).into_iter().find(|&c| doc.tag_name(c).is_some());
        let under = if doc.top_layer().is_empty() { html } else { Some(doc.root()) };
        if let Some(n) = under {
            hit.push((Rect { x: f32::MIN / 4.0, y: f32::MIN / 4.0, width: f32::MAX / 2.0, height: f32::MAX / 2.0 }, n));
        }
        // E99-M5: the frames' boxes go into the lists where they are painted.
        let frame_hits = |n, at, hit: &mut Vec<_>, svgs: &mut Vec<_>, scrollers: &mut Vec<_>| {
            frames::hits(self, n, at, hit, svgs, scrollers)
        };
        let frames = framed.then_some(&frame_hits as FrameHits<'_>);
        let mut walk =
            HitWalk { styled: &styled, doc, fonts, hit, svgs: Vec::new(), scrollers, range, focus, control: None, frames, sp: Space::default(), outer: Vec::new() };
        order::walk(&root, &styled, doc, &mut walk);
        // E234-M6: as `elements_at`.
        if doc.transition().is_some_and(|t| t.held.is_some()) {
            walk.hit.truncate(1);
        }
        walk.hit.iter_mut().for_each(|h| h.1 = doc.originating(h.1));
        let control = focus.zip(walk.control).and_then(|(n, (cb, sp))| {
            Some((n, cb, sp, styled.get(n)?.clone()))
        });
        if let Some((n, cb, sp, style)) = &control {
            info.caret = caret_rect(doc, style, fonts, *n, *cb, *sp);
        }
        self.caret_box.replace(control);
        // The shell scrolls the page itself: the root is not a scroller.
        walk.scrollers.retain(|s| s.1 != root.style.node());
        walk.range.remove(&root.style.node());
        (info.hit, info.svgs, info.scrollers) = (walk.hit, walk.svgs, walk.scrollers);
        self.scroll_range.replace(walk.range);
        collect_anchors(&root, doc, &mut Default::default(), &mut info.anchors);
        collect_links(&root, &styled, doc, base, &mut info.links);
        info.askers.push((0, self.asker())); // E143-M9
        if framed {
            frames::merge(self, focus, &mut info); // E99-M5: the frames' links and caret
        }
        // E197-M1
        let lists = info.links.iter_mut().map(|l| &mut l.0).chain(info.hit.iter_mut().map(|h| &mut h.0));
        let lists = lists.chain(info.svgs.iter_mut().map(|s| &mut s.1));
        lists.chain(info.scrollers.iter_mut().map(|s| &mut s.0)).for_each(|r| r.x -= self.left.get());
        kept.scrolls.clone_from(doc.scroll_offsets());
        } // E103-M5: the end of the lists a paint-only frame may keep

        lap(&mut clock, "frames + hit lists");
        // E101-M2: the selection's caret and highlight (nothing without one).
        let canvas_size = (width as f32 + self.left.get(), height as f32);
        let mut selected = selection::Painted::of(doc, &root, &styled, author, vp, fonts);
        info.caret = info.caret.or(selected.caret).map(|r| Rect { x: r.x - self.left.get(), ..r });
        // E108-M8: on a page shown whole, an image fixed to the window covers it.
        let view = Rect { height: view.height.min(canvas_size.1), ..view };
        // E152-M3: what is not in the layout (the text of an SVG) may need a font, too.
        let list = || loop {
            let list = build_display_list(&root, &styled, fonts, &images, doc, canvas_size);
            if !self.load_fonts() {
                break list;
            }
        };
        let (mut cmds, attached) = background::in_window(view, || selected.paint(list));
        let follows = follows || attached;
        shift::bake_transforms(&mut cmds);
        if self.left.get() != 0.0 {
            shift::shift_all(&mut cmds, (-self.left.get(), 0.0)); // E197-M1
        }
        self.geometry.replace(Some(selected.keep(root)));
        lap(&mut clock, "display list");
        let rows = rows.unwrap_or(0..height);
        let canvas = self.canvas(); // E99-M2
        // E103-M5: dirty rows — when the caller holds the pixels of the
        // frame before, with the same rows right, over the same canvas, only
        // the rows where the display lists differ are rastered again. A
        // child frame's pixels change without a command changing.
        let dirty = match (&*self.list.borrow(), &have) {
            (Some((was, w, h)), Some(p))
                if (*w, *h, p.width(), p.height()) == (width, height, width, height)
                    && kept.band == rows
                    && kept.canvas == Some(canvas)
                    && !framed
                    && !kept.framed =>
            {
                raster::changed_rows(was, &cmds, height)
            }
            _ => None,
        };
        lap(&mut clock, "display list comparison");
        let mut patched = None;
        let pixmap = match (dirty, have.as_deref_mut()) {
            (Some(dirty), Some(have)) => {
                let dirty = dirty.start.max(rows.start)..dirty.end.min(rows.end);
                if dirty.start < dirty.end {
                    let (w, h, rows) = (width, height, dirty.clone());
                    let draw =
                        || rasterize_rows_on(canvas, &cmds, w, h, rows.clone(), fonts, &images);
                    let mut part = draw();
                    while self.load_fonts() {
                        part = draw(); // E152-M3: the text of a canvas
                    }
                    let at = |row: u32| row as usize * width as usize * 4;
                    let bytes = at(dirty.start)..at(dirty.end);
                    have.data_mut()[bytes.clone()].copy_from_slice(&part.data()[bytes]);
                }
                patched = Some(dirty);
                None
            }
            _ => {
                let (w, h) = (width, height);
                let draw = |rows| rasterize_rows_on(canvas, &cmds, w, h, rows, fonts, &images);
                let mut drawn = draw(rows.clone());
                while self.load_fonts() {
                    drawn = draw(rows.clone()); // E152-M3: the text of a canvas
                }
                Some(drawn)
            }
        };
        lap(&mut clock, "raster");
        let reused = paint_only::Reused { layout: paint.is_some(), lists, rows: patched };
        if clock.is_some() && reused != Default::default() {
            eprintln!("[frame] {reused:?}");
        }
        self.fonts_seen.set(self.fonts.changes()); // E152-M3
        self.list.replace(Some((cmds, width, height)));
        self.images.replace(images.into_cache());
        let asks_scroll = styled.asks_scroll();
        self.kept.replace(paint_only::Kept {
            info: Some(info.clone()),
            focus,
            scrolls: kept.scrolls,
            scroll: self.scroll,
            left: self.left.get(),
            follows,
            asks_scroll,
            anchors,
            framed,
            canvas: Some(canvas),
            band: rows.clone(),
            boxes: false,
            #[cfg(test)]
            reused: reused.clone(),
        });
        // E225-M1: one that depends on the scrolling is made again with it.
        let containers = first_styled.is_some() || asks_scroll; // E103-M1
        let styled = first_styled.unwrap_or(styled);
        self.frame.replace(Some(Frame {
            containers,
            width: viewport_width,
            interaction: doc.interaction(),
            styled,
            at_seconds,
            is_static,
            version: self.doc.mutation_version(), // E100-M3: not the SMIL copy's
            smil,
            changes: self.session.as_ref().map_or(0, |s| s.animation_changes()),
        }));
        // E103-M5: `STARFISH_CHECK_INCREMENTAL` — the same frame in full.
        if paint_only::checking() && reused != Default::default() {
            let frame = self.frame.take().expect("stored above");
            let mine = self.list.take().expect("stored above").0;
            let none = paint_only::Reuse::default();
            let (full, full_info) = self.render_styled(
                frame.styled,
                vp,
                viewport_width,
                at_seconds,
                Some(rows.clone()),
                none,
            );
            let list = self.list.borrow();
            let list = &list.as_ref().expect("a render keeps its list").0;
            let shown = pixmap.as_ref().or(have.as_deref()).expect("painted somewhere");
            let full = full.expect("no pixmap to patch");
            let band = rows.clone();
            paint_only::check(&reused, band, (&mine, shown, &info), (list, &full, &full_info));
            #[cfg(test)]
            self.kept.borrow_mut().reused.clone_from(&reused); // not the full render's
        }
        (pixmap, info)
    }
}

/// E103-M1: with `STARFISH_FRAME_TIMES` set, the phases of every render go
/// to stderr (`[frame] layout 12.34 ms`): what a mutation frame costs where.
fn frame_clock() -> Option<std::time::Instant> {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    ON.get_or_init(|| std::env::var_os("STARFISH_FRAME_TIMES").is_some())
        .then(std::time::Instant::now)
}

/// E103-M1: print the time since the last lap of `clock` as `phase`.
fn lap(clock: &mut Option<std::time::Instant>, phase: &str) {
    if let Some(start) = clock {
        eprintln!("[frame] {phase} {:.2} ms", start.elapsed().as_secs_f64() * 1e3);
        *start = std::time::Instant::now();
    }
}

/// Surface captured `console`/script-error output: `render_document` returns
/// only a `Pixmap` (its signature must not change), so script output is made
/// visible by printing — warnings/errors to stderr, the rest to stdout.
/// Whether any author rule uses `:hover`/`:active`/`:focus*`/`:target`.
// shortcut: detected from the sheets' Debug text (PseudoClass variant names) —
// may over-report (costing only a redundant render), never under-reports; walk
// the selectors if this format shows up in profiles.
fn uses_interaction_state(author: &[Stylesheet]) -> bool {
    let dbg = format!("{author:?}");
    ["Hover", "Active", "Focus", "Target"].iter().any(|v| dbg.contains(v))
}

/// E105-M2: something a page's scripts said.
#[derive(Debug, Clone, PartialEq)]
pub enum PageMessage {
    /// A `console` call.
    Console(ConsoleLevel, String),
    /// What an uncaught exception says.
    Error(String),
}

thread_local! {
    static CAPTURED: std::cell::RefCell<Option<Vec<PageMessage>>> = const { std::cell::RefCell::new(None) };
}

/// E105-M2: run `f`; what the scripts it runs say is given back instead of
/// printed.
pub fn capture_console<R>(f: impl FnOnce() -> R) -> (R, Vec<PageMessage>) {
    let before = CAPTURED.replace(Some(Vec::new()));
    let out = f();
    (out, CAPTURED.replace(before).unwrap_or_default())
}

/// E99-M2: `frame` marks the output of a child frame the render loaded
/// (its scripts run in a context of their own), so a reader of the page's
/// own lines — the WPT runner's `[console] WPTR …` — does not take a frame's
/// for the page's.
fn report_console(
    console: &[starfish_js::ConsoleMessage],
    errors: &[starfish_js::ScriptError],
    frame: bool,
) {
    // E105-M2: an embedder takes it.
    let captured = CAPTURED.with_borrow_mut(|sink| {
        let Some(sink) = sink else { return false };
        sink.extend(console.iter().map(|m| PageMessage::Console(m.level, m.text.clone())));
        sink.extend(errors.iter().map(|e| PageMessage::Error(e.message.clone())));
        true
    });
    if captured {
        return;
    }
    let frame = if frame { "[frame] " } else { "" };
    for m in console {
        match m.level {
            ConsoleLevel::Error | ConsoleLevel::Warn => eprintln!("[console] {frame}{}", m.text),
            _ => println!("[console] {frame}{}", m.text),
        }
    }
    for e in errors {
        eprintln!("[script error] {frame}{}", e.message);
    }
}

/// Render a local HTML file by path: builds a `file://` base URL and a
/// `LocalLoader`, reads the file, and renders it. The CLI's normal path.
pub fn render_path(path: &Path, viewport_width: f32) -> Result<Pixmap, LoadError> {
    let base = starfish_net::file_url_from_path(path)?;
    // E98-M2: decode by the file's BOM / `<meta charset>` (was UTF-8 only).
    let bytes = std::fs::read(path).map_err(LoadError::Io)?;
    let (html, encoding) = starfish_net::decode_html(&bytes, None);
    let page = Page::load_encoded(
        &html,
        encoding,
        &[],
        &base,
        viewport_width,
        &LocalLoader,
        MediaPrefs::default(),
    );
    Ok(page.render(viewport_width, 0.0).0)
}

/// Fetch and render a document by absolute `Url` (http/https/file) through a
/// scheme `RouterLoader`: GETs the document bytes, then `render_document` so
/// linked CSS + images resolve and fetch over the same router. The document's
/// own URL is the base, so relative resources resolve against it.
pub fn render_url(url: &Url, viewport_width: f32) -> Result<Pixmap, LoadError> {
    // CachingLoader dedupes the document/CSS/image fetches by URL within this
    // render (e.g. the same <link href> twice → fetched once).
    let loader = CachingLoader::new(RouterLoader::new());
    let res = loader.document(url, &|_| true)?;
    // E98-M2: BOM / Content-Type charset / `<meta charset>` sniffing.
    let (html, encoding) = starfish_net::decode_html(&res.bytes, res.content_type.as_deref());
    // Resolve the page's relative sub-resources against the final (post-redirect)
    // URL, not the original input, so a 302 doesn't drop relative CSS/images.
    let base = res.final_url.as_ref().unwrap_or(url);
    let page = Page::load_encoded(
        &html,
        encoding,
        &res.headers,
        base,
        viewport_width,
        &loader,
        MediaPrefs::default(),
    );
    Ok(page.render(viewport_width, 0.0).0)
}

/// BACK-COMPAT shim (E2-M4 API): render an HTML string with a base *directory*.
/// Builds a trailing-slash `file://` directory base from `base_dir` and a
/// `LocalLoader`, then delegates to `render_document`. The directory base joins
/// relative `src`/`href` exactly like the old `base_dir.join`, so existing
/// callers and the paint unit tests are unaffected.
pub fn render_html(html: &str, viewport_width: f32, base_dir: &Path) -> Pixmap {
    let dir = if base_dir.is_absolute() {
        base_dir.to_path_buf()
    } else {
        std::env::current_dir().unwrap_or_default().join(base_dir)
    };
    let base = Url::from_directory_path(&dir)
        .unwrap_or_else(|()| Url::parse("file:///").expect("static file URL"));
    render_document(html, &base, viewport_width, &LocalLoader)
}

/// BACK-COMPAT shim (E2-M4): base = current working directory. Keeps image-free
/// callers/tests compiling with a single argument fewer.
pub fn render_html_cwd(html: &str, viewport_width: f32) -> Pixmap {
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    render_html(html, viewport_width, &cwd)
}

/// Paint an already-laid-out box tree to a pixmap of the given device size.
/// `doc` is threaded so SVG subtrees flatten into self-contained paint commands
/// at display-list build time (E9-M1).
pub fn paint(
    layout_root: &LayoutBox,
    styled: &StyledTree,
    fonts: &FontDb,
    images: &ImageStore<'_>,
    doc: &Document,
    width: u32,
    height: u32,
) -> Pixmap {
    let canvas = (width as f32, height as f32);
    let mut cmds = build_display_list(layout_root, styled, fonts, images, doc, canvas);
    shift::bake_transforms(&mut cmds);
    rasterize(&cmds, width, height, fonts, images)
}

#[cfg(test)]
#[cfg_attr(not(feature = "js"), allow(dead_code, unused_imports))] // E104-M5: helpers of the gated tests
mod tests {
    use super::*;

    fn px(pm: &Pixmap, x: u32, y: u32) -> (u8, u8, u8, u8) {
        let p = pm.pixel(x, y).expect("in bounds");
        // tiny-skia premultiplied; for opaque pixels these equal straight bytes.
        (p.red(), p.green(), p.blue(), p.alpha())
    }

    // --- E3-M1: document-order author CSS via collect_author_sheets ---

    use starfish_net::{file_url_from_path, LocalLoader};

    /// A fresh temp dir for E3-M1 fixtures.
    fn e3_dir() -> PathBuf {
        use std::sync::atomic::{AtomicU32, Ordering};
        static N: AtomicU32 = AtomicU32::new(0);
        let n = N.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("starfish-e3m1-{}-{n}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// A `file://` base URL for a document `index.html` living in `dir`.
    fn base_in(dir: &Path) -> Url {
        file_url_from_path(&dir.join("index.html")).unwrap()
    }

    /// E138: `html` in a page 100px wide without a margin.
    fn painted(html: &str) -> Pixmap {
        let css = "body{margin:0}div{height:20px}";
        let html = format!("<!DOCTYPE html><style>{css}</style>{html}");
        render_document(&html, &base_in(&e3_dir()), 100.0, &LocalLoader)
    }

    /// E138-M1: what `will-change` or `backdrop-filter` makes a Backdrop Root
    /// keeps the page from the backdrop filters in it.
    #[test]
    fn backdrop_filter_stops_at_a_backdrop_root() {
        let at = |css: &str| {
            let inner = "<div style='backdrop-filter:invert(1)'></div>";
            let root = format!("<div style='{css}'>{inner}</div>");
            px(&painted(&format!("<div style='background:#0ff'>{root}</div>")), 5, 5)
        };
        assert_eq!(at(""), (255, 0, 0, 255));
        for css in ["backdrop-filter:invert(0)", "will-change:opacity", "view-transition-name:a"] {
            assert_eq!(at(css), (0, 255, 255, 255), "{css}");
        }
        assert_eq!(at("will-change:transform"), (255, 0, 0, 255));
    }

    /// E138-M2: `url()` in `backdrop-filter`; a missing `<filter>` drops the list.
    #[cfg(feature = "svg-filters")]
    #[test]
    fn backdrop_filter_runs_an_svg_filter() {
        let at = |list: &str| {
            let svg = "<svg style='display:none'><filter id=f color-interpolation-filters=sRGB>\
                <feColorMatrix values='0 1 0 0 0  1 0 0 0 0  0 0 1 0 0  0 0 0 1 0'/>\
                </filter></svg>";
            let inner = format!("<div style='backdrop-filter:{list}'></div>");
            px(&painted(&format!("<div style='background:#f0f'>{inner}</div>{svg}")), 5, 5)
        };
        assert_eq!(at("url(#f)"), (0, 255, 255, 255));
        assert_eq!(at("url(#f) invert(1)"), (255, 0, 0, 255));
        assert_eq!(at("url(#none) invert(1)"), (255, 0, 255, 255));
    }

    /// E138-M3: `clip-path` on a box: `url()` with its units and `clip-rule`, the
    /// margin box as the margins are set, and the clip after the filter.
    #[test]
    fn clip_path_of_a_box() {
        let red = |x: u32, css: &str, clip: &str| {
            let clip = format!("<svg width=0 height=0><clipPath id=c {clip}</clipPath></svg>");
            let css = format!("width:40px;height:40px;background:red;{css}");
            px(&painted(&format!("<div style='{css}'></div>{clip}")), x, 20) == (255, 0, 0, 255)
        };
        let ring = "><path clip-rule=evenodd d='M0 0H30V40H0zM10 10V30H20V10z'/>";
        let at = |x| red(x, "clip-path:url(#c)", ring);
        assert_eq!([5, 15, 25, 35].map(at), [true, false, true, false]);
        let half = "clipPathUnits=objectBoundingBox><rect width=.5 height=1 />";
        let at = |x| red(x, "margin-left:20px;clip-path:url(#c)", half);
        assert_eq!([25, 35, 45].map(at), [true, true, false]);
        let scaled = "style='transform:scale(20);'><rect width=1 height=2 />";
        let at = |x| red(x, "clip-path:url(#c)", scaled);
        assert_eq!([15, 25].map(at), [true, false]);
        assert!(red(35, "clip-path:url(#none)", half));
        // The margin box is 40 + 20 wide, not as wide as the page.
        let at = |x| red(x, "margin-right:20px;clip-path:inset(0 50% 0 0) margin-box", half);
        assert_eq!([25, 35].map(at), [true, false]);
        let shadow = "filter:drop-shadow(40px 0 red);clip-path:inset(0)";
        assert_eq!([35, 45].map(|x| red(x, shadow, half)), [true, false]);
    }

    /// E138-M5: a sharp shadow has the edges and the color of a background, and an
    /// inline box has one.
    #[test]
    fn sharp_shadow_paints_as_a_background() {
        let color = "rgba(255,165,0,.5)";
        let page = |a: &str, b: &str| {
            let boxes = format!("<div style='width:20px;{a}'><div style='{b}'></div></div>");
            painted(&format!("<div style='height:9.6px'></div>{boxes}"))
        };
        let outer = page(&format!("box-shadow:30px 0 {color}"), "");
        let same = page("", &format!("width:20px;margin-left:30px;background:{color}"));
        assert!(outer.data() == same.data());
        let inset = page(&format!("box-shadow:inset 0 5px {color}"), "");
        let same = page("", &format!("height:5px;background:{color}"));
        assert!(inset.data() == same.data());
        let inline = painted("<span style='box-shadow:50px 0 blue'>x</span>");
        assert_eq!(px(&inline, 52, 10), (0, 0, 255, 255));
    }

    /// E138-M6: a filter brings what is left of the page into it.
    #[test]
    fn filter_reaches_outside_the_page() {
        let at = |x: u32, css: &str| {
            let css = format!("position:absolute;left:-60px;width:40px;background:red;{css}");
            px(&painted(&format!("<div></div><div style='top:0;{css}'></div>")), x, 10)
        };
        let shadow = "filter:drop-shadow(70px 0 blue)";
        assert_eq!([5, 15, 45, 55].map(|x| at(x, shadow).0), [255, 0, 0, 255]);
        assert_eq!(at(15, &format!("{shadow};opacity:.5")), (128, 128, 255, 255));
    }

    /// E138-M7: a piece of an SVG border image is stretched to its place.
    #[test]
    fn svg_border_image_is_stretched() {
        let svg = "<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 2 2'>\
            <rect width='1' height='2' fill='red'/>\
            <rect x='1' width='1' height='2' fill='blue'/></svg>";
        let dir = e3_dir();
        std::fs::write(dir.join("i.svg"), svg).unwrap();
        let html = "<body style='margin:0;width:40px;height:0;border:10px solid;\
            border-image:url(i.svg) 50%/10px 30px'>";
        let page = render_document(html, &base_in(&dir), 100.0, &LocalLoader);
        assert_eq!([2, 28].map(|x| px(&page, x, 5)), [(255, 0, 0, 255); 2]);
        assert_eq!([32, 58].map(|x| px(&page, x, 15)), [(0, 0, 255, 255); 2]);
    }

    /// E138-M9: the corners and the `clip-path` of a box cut its backdrop filter.
    #[test]
    fn backdrop_filter_is_clipped_with_its_box() {
        let inverted = |css: &str| {
            let inner = format!("<div style='width:20px;backdrop-filter:invert(1);{css}'></div>");
            let page = painted(&format!("<div style='background:#0ff'>{inner}</div>"));
            [1, 10].map(|x| px(&page, x, x) == (255, 0, 0, 255))
        };
        assert_eq!(inverted(""), [true, true]);
        let filtered = "clip-path:inset(4px);filter:invert(0)";
        for css in ["border-radius:10px", "clip-path:circle(8px)", filtered] {
            assert_eq!(inverted(css), [false, true], "{css}");
        }
    }

    /// E138-M10: a `clip-path` half way between two shapes, or at the near one.
    #[test]
    fn clip_path_animates() {
        let red = |from: &str, to: &str| {
            let frames = format!("@keyframes k{{from{{clip-path:{from}}}to{{clip-path:{to}}}}}");
            let css = "width:40px;background:red;animation:k 10s -5s linear paused";
            let page = painted(&format!("<style>{frames}</style><div style='{css}'></div>"));
            [5, 15, 25, 35].map(|x| px(&page, x, 10) == (255, 0, 0, 255))
        };
        assert_eq!(red("inset(0 40px 0 0)", "inset(0)"), [true, true, false, false]);
        let path = "path('M20 0h20v20h-20z')";
        let shape = "shape(from 0 0, hline by 50%, vline by 20px, hline to 0, close)";
        assert_eq!(red(path, shape), [false, true, true, false]);
        assert_eq!(red("circle(0)", path), [false, false, true, true]);
    }

    #[test]
    fn collect_author_sheets_inline_only() {
        let dir = e3_dir();
        let doc = starfish_html::parse(
            "<html><head><style>p{color:red}</style></head><body>x</body></html>",
        );
        let sheets = collect_author_sheets(&doc, &base_in(&dir), &LocalLoader);
        assert_eq!(sheets.len(), 1);
    }

    #[test]
    fn linked_then_inline_inline_wins() {
        // <link>(red) before <style>(blue): document order → blue wins.
        let dir = e3_dir();
        std::fs::write(dir.join("theme.css"), "p{color:red}").unwrap();
        let html = "<html><head>\
            <link rel='stylesheet' href='theme.css'>\
            <style>p{color:blue}</style>\
            </head><body><p>hi</p></body></html>";
        let doc = starfish_html::parse(html);
        let sheets = collect_author_sheets(&doc, &base_in(&dir), &LocalLoader);
        assert_eq!(sheets.len(), 2, "linked + inline");
        // Render and sample the glyph color region: blue text, no red.
        let pm = render_document(html, &base_in(&dir), 200.0, &LocalLoader);
        assert!(
            has_color(&pm, |r, g, b| b > 120 && r < 80 && g < 80),
            "expected blue text"
        );
        assert!(
            !has_color(&pm, |r, g, b| r > 120 && g < 80 && b < 80),
            "no red text"
        );
    }

    #[test]
    fn inline_then_linked_linked_wins() {
        // <style>(blue) before <link>(red): document order → red wins.
        let dir = e3_dir();
        std::fs::write(dir.join("theme.css"), "p{color:red}").unwrap();
        let html = "<html><head>\
            <style>p{color:blue}</style>\
            <link rel='stylesheet' href='theme.css'>\
            </head><body><p>hi</p></body></html>";
        let pm = render_document(html, &base_in(&dir), 200.0, &LocalLoader);
        assert!(
            has_color(&pm, |r, g, b| r > 120 && g < 80 && b < 80),
            "expected red text"
        );
        assert!(
            !has_color(&pm, |r, g, b| b > 120 && r < 80 && g < 80),
            "no blue text"
        );
    }

    #[test]
    fn missing_link_is_skipped_no_panic() {
        let dir = e3_dir();
        let html = "<html><head>\
            <link rel='stylesheet' href='missing.css'>\
            <style>p{color:green}</style>\
            </head><body><p>hi</p></body></html>";
        let doc = starfish_html::parse(html);
        let sheets = collect_author_sheets(&doc, &base_in(&dir), &LocalLoader);
        assert_eq!(sheets.len(), 1, "missing link skipped");
        // Renders without panic, green text present.
        let pm = render_document(html, &base_in(&dir), 200.0, &LocalLoader);
        assert!(
            has_color(&pm, |r, g, b| g > 120 && r < 80 && b < 80),
            "expected green text"
        );
    }

    #[test]
    fn link_without_href_or_non_stylesheet_rel_skipped() {
        let dir = e3_dir();
        let html = "<html><head>\
            <link rel='stylesheet'>\
            <link rel='icon' href='theme.css'>\
            <style>p{color:red}</style>\
            </head><body><p>hi</p></body></html>";
        let doc = starfish_html::parse(html);
        let sheets = collect_author_sheets(&doc, &base_in(&dir), &LocalLoader);
        assert_eq!(sheets.len(), 1, "only the <style> sheet");
    }

    /// True if any pixel in the top text band satisfies `pred(r,g,b)`.
    fn has_color(pm: &Pixmap, pred: impl Fn(u8, u8, u8) -> bool) -> bool {
        for y in 0..pm.height().min(40) {
            for x in 0..pm.width().min(160) {
                let (r, g, b, _) = px(pm, x, y);
                if pred(r, g, b) {
                    return true;
                }
            }
        }
        false
    }

    #[test]
    fn render_document_relative_img_resolves_and_loads() {
        let dir = e3_dir();
        write_e3_png(&dir.join("px.png"));
        let html = "<html><head><style>body{margin:0} img{display:block}</style></head>\
            <body><img src='px.png' width='4' height='4'></body></html>";
        let pm = render_document(html, &base_in(&dir), 50.0, &LocalLoader);
        assert_eq!(px(&pm, 0, 0), (255, 0, 0, 255)); // TL red
        assert_eq!(px(&pm, 3, 0), (0, 255, 0, 255)); // TR green
        assert_eq!(px(&pm, 0, 3), (0, 0, 255, 255)); // BL blue
        assert_eq!(px(&pm, 3, 3), (255, 255, 255, 255)); // BR white
    }

    #[test]
    fn render_document_subdir_img_resolves() {
        let dir = e3_dir();
        let sub = dir.join("img");
        std::fs::create_dir_all(&sub).unwrap();
        write_e3_png(&sub.join("px.png"));
        let html = "<html><head><style>body{margin:0} img{display:block}</style></head>\
            <body><img src='img/px.png' width='4' height='4'></body></html>";
        let pm = render_document(html, &base_in(&dir), 50.0, &LocalLoader);
        assert_eq!(px(&pm, 0, 0), (255, 0, 0, 255)); // TL red
    }

    #[test]
    fn render_document_broken_img_no_panic() {
        let dir = e3_dir();
        let html = "<html><head><style>body{margin:0} img{display:block}</style></head>\
            <body><img src='nope.png' width='30' height='30'></body></html>";
        let pm = render_document(html, &base_in(&dir), 50.0, &LocalLoader);
        // interior of the placeholder box stays white; grey border on top edge.
        assert_eq!(px(&pm, 25, 25), (255, 255, 255, 255));
        assert_eq!(px(&pm, 5, 0), (0xc0, 0xc0, 0xc0, 255));
    }

    // E53-M2: `p::before{content:url(px.png)}` decodes the url and paints the
    // image as a generated replaced box before the element's content.
    #[test]
    fn content_url_pseudo_paints_image() {
        let dir = e3_dir();
        write_e3_png(&dir.join("px.png"));
        let html = "<html><head><style>body{margin:0} p{margin:0} \
            p::before{content:url(px.png);vertical-align:top}</style></head>\
            <body><p>hi</p></body></html>";
        let pm = render_document(html, &base_in(&dir), 50.0, &LocalLoader);
        // The 2×2 image sits at the top-left (before the text): TL red.
        assert_eq!(px(&pm, 0, 0), (255, 0, 0, 255));
        assert_eq!(px(&pm, 1, 0), (0, 255, 0, 255)); // TR green
    }

    #[test]
    fn render_document_infinite_font_size_no_panic() {
        // CSS `1e999px` tokenizes to f32::INFINITY; the size must be sanitized
        // before reaching the rasteriser so the render does not panic.
        let dir = e3_dir();
        let html = "<html><head><style>p{font-size:1e999px}</style></head>\
            <body><p>hi</p></body></html>";
        let pm = render_document(html, &base_in(&dir), 200.0, &LocalLoader);
        assert!(pm.width() > 0 && pm.height() > 0, "valid pixmap");
    }

    /// Write a 2×2 PNG (TL red, TR green, BL blue, BR white) at `path`.
    fn write_e3_png(path: &Path) {
        let mut img = image::RgbaImage::new(2, 2);
        img.put_pixel(0, 0, image::Rgba([255, 0, 0, 255]));
        img.put_pixel(1, 0, image::Rgba([0, 255, 0, 255]));
        img.put_pixel(0, 1, image::Rgba([0, 0, 255, 255]));
        img.put_pixel(1, 1, image::Rgba([255, 255, 255, 255]));
        img.save(path).unwrap();
    }

    /// E108-M4: the body's background is the canvas's, and the page reaches to
    /// what is positioned or overflows below the body — in a window, at least
    /// to its end — unless the window hides its overflow.
    #[test]
    fn the_canvas_covers_the_page() {
        let page = |style: &str, height: Option<f32>| {
            let html = format!(
                "<body style='margin:10px;height:20px;background:#00f;{style}'>\
                 <div style='position:absolute;top:60px;width:10px;height:40px;background:#f00'>"
            );
            let prefs = MediaPrefs { height, ..Default::default() };
            let base = Url::parse("about:blank").unwrap();
            Page::load(&html, &base, 100.0, LocalLoader, prefs).render(100.0, 0.0).0
        };
        let shown = page("", None);
        assert_eq!(shown.height(), 100);
        assert_eq!(px(&shown, 0, 0), (0, 0, 255, 255));
        assert_eq!(px(&shown, 15, 99), (255, 0, 0, 255));
        assert_eq!(px(&shown, 99, 99), (0, 0, 255, 255));
        let window = page("background:rgba(0,0,255,0.5)", Some(150.0));
        assert_eq!(window.height(), 150);
        assert_eq!(px(&window, 15, 15), px(&window, 99, 149), "painted once");
        assert_eq!(page("overflow:hidden", None).height(), 40);
    }

    #[test]
    fn dimensions_match_viewport_and_height() {
        let html = "<html><body><div style='x'>hi</div></body></html>";
        let pm = render_html_cwd(html, 800.0);
        assert_eq!(pm.width(), 800);
        assert!(pm.height() >= 1);
    }

    #[test]
    fn empty_html_does_not_panic() {
        let pm = render_html_cwd("", 200.0);
        assert_eq!(pm.width(), 200);
        assert!(pm.height() >= 1);
    }

    #[test]
    fn infinite_width_does_not_panic_and_clamps() {
        let html = "<html><body><p>hi</p></body></html>";
        let pm = render_html_cwd(html, f32::INFINITY);
        assert!(pm.width() >= 1 && pm.width() <= MAX_DIMENSION);
        assert!(pm.height() >= 1 && pm.height() <= MAX_DIMENSION);
    }

    #[test]
    fn zero_and_negative_width_clamp_to_at_least_one() {
        let html = "<html><body><p>hi</p></body></html>";
        let pm0 = render_html_cwd(html, 0.0);
        assert!(pm0.width() >= 1);
        let pm_neg = render_html_cwd(html, -42.0);
        assert!(pm_neg.width() >= 1);
        let pm_nan = render_html_cwd(html, f32::NAN);
        assert!(pm_nan.width() >= 1);
    }

    #[test]
    fn huge_finite_width_clamps_to_max() {
        let html = "<html><body><p>hi</p></body></html>";
        let pm = render_html_cwd(html, 1e9);
        assert_eq!(pm.width(), MAX_DIMENSION);
    }

    #[test]
    fn solid_block_pixel_is_background_color() {
        let html = "<html><head><style>\
            body{margin:0} div{width:100px;height:50px;background:#ff0000}\
            </style></head><body><div></div></body></html>";
        let pm = render_html_cwd(html, 200.0);
        assert_eq!(pm.width(), 200);
        // inside the block → red.
        assert_eq!(px(&pm, 10, 10), (255, 0, 0, 255));
        // outside the block (to the right) → white.
        assert_eq!(px(&pm, 150, 10), (255, 255, 255, 255));
    }

    #[test]
    fn border_pixel_is_border_color() {
        let html = "<html><head><style>\
            body{margin:0} div{width:100px;height:50px;border:5px solid #0000ff}\
            </style></head><body><div></div></body></html>";
        let pm = render_html_cwd(html, 200.0);
        // top border band (y in 0..5) → blue.
        assert_eq!(px(&pm, 50, 2), (0, 0, 255, 255));
        // interior (no background) → white.
        assert_eq!(px(&pm, 50, 25), (255, 255, 255, 255));
    }

    #[test]
    fn text_region_has_non_white_pixels() {
        let html = "<html><head><style>\
            body{margin:0} p{margin:0;color:#000000;font-size:20px}\
            </style></head><body><p>Hello</p></body></html>";
        let pm = render_html_cwd(html, 200.0);
        // scan the first line region for any non-white pixel.
        let mut found = false;
        'scan: for y in 0..pm.height().min(30) {
            for x in 0..pm.width().min(120) {
                let (r, g, b, _) = px(&pm, x, y);
                if (r, g, b) != (255, 255, 255) {
                    found = true;
                    break 'scan;
                }
            }
        }
        assert!(found, "expected glyph pixels in the text region");
        // a region well below the single line of text stays white.
        let h = pm.height();
        if h > 60 {
            assert_eq!(px(&pm, 150, h - 5), (255, 255, 255, 255));
        }
    }

    // --- E2-M4: <img> end-to-end pixels ---

    /// Write a 2×2 PNG (TL red, TR green, BL blue, BR white) into a fresh temp
    /// dir and return that dir.
    fn fixture_dir_with_png() -> PathBuf {
        use std::sync::atomic::{AtomicU32, Ordering};
        static N: AtomicU32 = AtomicU32::new(0);
        let n = N.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("starfish-m4-{}-{n}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut img = image::RgbaImage::new(2, 2);
        img.put_pixel(0, 0, image::Rgba([255, 0, 0, 255]));
        img.put_pixel(1, 0, image::Rgba([0, 255, 0, 255]));
        img.put_pixel(0, 1, image::Rgba([0, 0, 255, 255]));
        img.put_pixel(1, 1, image::Rgba([255, 255, 255, 255]));
        img.save(dir.join("px.png")).unwrap();
        dir
    }

    #[test]
    fn img_upscaled_pixels_match_source() {
        let dir = fixture_dir_with_png();
        // 2×2 image upscaled to 4×4 at the origin; nearest-neighbour quadrants.
        let html = "<html><head><style>body{margin:0} img{display:block}</style></head>\
            <body><img src='px.png' width='4' height='4'></body></html>";
        let pm = render_html(html, 50.0, &dir);
        assert_eq!(px(&pm, 0, 0), (255, 0, 0, 255)); // TL red
        assert_eq!(px(&pm, 3, 0), (0, 255, 0, 255)); // TR green
        assert_eq!(px(&pm, 0, 3), (0, 0, 255, 255)); // BL blue
        assert_eq!(px(&pm, 3, 3), (255, 255, 255, 255)); // BR white
    }

    #[test]
    fn broken_img_render_does_not_panic() {
        let dir = fixture_dir_with_png();
        let html = "<html><head><style>body{margin:0} img{display:block}</style></head>\
            <body><img src='nope.png' width='30' height='30'></body></html>";
        let pm = render_html(html, 50.0, &dir);
        // no blit; interior of the placeholder box stays white.
        assert_eq!(px(&pm, 25, 25), (255, 255, 255, 255));
        // placeholder grey border pixel on the top edge.
        assert_eq!(px(&pm, 5, 0), (0xc0, 0xc0, 0xc0, 255));
    }

    #[test]
    fn img_huge_attr_render_does_not_hang() {
        let dir = fixture_dir_with_png();
        // A decodable image scaled to a colossal width/height: the pixmap is
        // clamped to MAX_DIMENSION, and the blit must not iterate the unclamped
        // 1e8×1e8 dest (which would spin for >30s).
        let html = "<html><head><style>body{margin:0} img{display:block}</style></head>\
            <body><img src='px.png' width='100000000' height='100000000'></body></html>";
        let start = std::time::Instant::now();
        let pm = render_html(html, 50.0, &dir);
        assert!(
            start.elapsed().as_secs() < 5,
            "huge-attr img render hung ({:?})",
            start.elapsed()
        );
        // Height (driven by the colossal img) is clamped to the max dimension;
        // the visible top-left still samples red.
        assert_eq!(pm.width(), 50);
        assert_eq!(pm.height(), MAX_DIMENSION);
        assert_eq!(px(&pm, 0, 0), (255, 0, 0, 255));
    }

    #[test]
    fn img_inf_attr_falls_back_to_intrinsic() {
        let dir = fixture_dir_with_png();
        // width=inf must be rejected by attr_px (non-finite) → falls back to the
        // 2×2 intrinsic size rather than producing an infinite used size.
        let html = "<html><head><style>body{margin:0} img{display:block}</style></head>\
            <body><img src='px.png' width='inf'></body></html>";
        let pm = render_html(html, 50.0, &dir);
        assert!(pm.height() < MAX_DIMENSION);
        assert_eq!(px(&pm, 0, 0), (255, 0, 0, 255));
    }

    // --- E2-M5: gradient / border-radius / box-shadow / opacity pixels ---

    #[test]
    fn gradient_to_bottom_varies_top_to_bottom() {
        let html = "<html><head><style>\
            body{margin:0} div{width:100px;height:100px;\
            background:linear-gradient(to bottom, #ff0000, #0000ff)}\
            </style></head><body><div></div></body></html>";
        let pm = render_html_cwd(html, 100.0);
        let (rt, _, bt, _) = px(&pm, 50, 2);
        let (rb, _, bb, _) = px(&pm, 50, 97);
        // top is red-dominant, bottom is blue-dominant.
        assert!(rt > bt, "top red>blue: {:?}", px(&pm, 50, 2));
        assert!(bb > rb, "bottom blue>red: {:?}", px(&pm, 50, 97));
        // red decreases and blue increases top→bottom.
        assert!(rb < rt, "red decreases downward");
        assert!(bt < bb, "blue increases downward");
    }

    #[test]
    fn gradient_to_right_varies_left_to_right() {
        let html = "<html><head><style>\
            body{margin:0} div{width:100px;height:100px;\
            background:linear-gradient(to right, #ff0000, #0000ff)}\
            </style></head><body><div></div></body></html>";
        let pm = render_html_cwd(html, 100.0);
        let (rl, _, bl, _) = px(&pm, 2, 50);
        let (rr, _, br, _) = px(&pm, 97, 50);
        assert!(rl > bl, "left red-dominant");
        assert!(br > rr, "right blue-dominant");
    }

    #[test]
    fn rounded_corner_is_background_through() {
        let html = "<html><head><style>\
            body{margin:0} div{width:100px;height:100px;background:#ff0000;border-radius:30px}\
            </style></head><body><div></div></body></html>";
        let pm = render_html_cwd(html, 100.0);
        // a corner pixel shows the white canvas through the rounded cut.
        assert_eq!(px(&pm, 1, 1), (255, 255, 255, 255));
        // center is red.
        assert_eq!(px(&pm, 50, 50), (255, 0, 0, 255));
        // top-edge midpoint (the straight part) is red.
        assert_eq!(px(&pm, 50, 1), (255, 0, 0, 255));
    }

    #[test]
    fn box_shadow_paints_dark_pixels_at_offset() {
        // A tall wrapper keeps the page height ≥ the shadow's bottom edge.
        let html = "<html><head><style>\
            body{margin:0} #w{height:120px} \
            #b{width:50px;height:50px;background:#ffffff;box-shadow:10px 10px 0 0 #000000}\
            </style></head><body><div id='w'><div id='b'></div></div></body></html>";
        let pm = render_html_cwd(html, 120.0);
        // inside the shadow rect but outside the 50×50 box → dark.
        let (r, g, b, _) = px(&pm, 58, 58);
        assert!(
            r < 60 && g < 60 && b < 60,
            "shadow pixel dark: {:?}",
            px(&pm, 58, 58)
        );
        // box interior covers its own shadow → white.
        assert_eq!(px(&pm, 25, 25), (255, 255, 255, 255));
        // far from both → white.
        assert_eq!(px(&pm, 110, 110), (255, 255, 255, 255));
    }

    #[test]
    fn box_shadow_blur_is_a_gradient() {
        let html = "<html><head><style>\
            body{margin:0} div{width:50px;height:50px;background:#ffffff;\
            box-shadow:0px 0px 8px 0 #000000}\
            </style></head><body><div></div></body></html>";
        let pm = render_html_cwd(html, 120.0);
        // Just outside the box edge a blurred shadow gives a grey (between black
        // and white) — scan the band right of the box for a grey pixel.
        let mut found_grey = false;
        for x in 50..70 {
            let (r, _, _, _) = px(&pm, x, 25);
            if r > 20 && r < 235 {
                found_grey = true;
                break;
            }
        }
        assert!(
            found_grey,
            "expected a grey blurred-shadow pixel right of the box"
        );
    }

    /// E152-M5: a box of any height with a border and a gradient: only what is seen of the
    /// gradient takes memory, and it is where it would be.
    #[test]
    fn gradients_in_giant_boxes() {
        let at = |css: &str| {
            let html = format!("<style>body {{ margin: 0 }} div {{ {css} }}</style><div></div>");
            let base = Url::parse("http://page.test/").unwrap();
            let page = Page::load(&html, &base, 40.0, &LocalLoader, MediaPrefs::default());
            let (pm, _) = page.render_rows(40.0, 0.0, Some(0..60));
            let at = [5, 15, 25, 35].map(|y| pm.pixel(20, y).unwrap());
            at.map(|p| (p.red(), p.green(), p.blue()))
        };
        let (red, blue) = ((255, 0, 0), (0, 0, 255));
        for more in ["", "border-radius: 9px;", "background-repeat: no-repeat;"] {
            let image = "linear-gradient(red 10px, blue 0)";
            let css = format!("height: 1000000px; border: 1px solid; background: {image}; {more}");
            assert_eq!(at(&css), [red, blue, blue, blue], "{more}");
            let css = css.replace("1000000px", "160000000px").replace("blue 0", "red");
            assert_eq!(at(&css), [red; 4], "{more}");
        }
        let end = "height: 80px; background: linear-gradient(to top, red 10px, blue 0) \
                   0 -999980px / 100% 1000000px";
        assert_eq!(at(end), [blue, red, blue, blue]);
        let round = "conic-gradient(red, red)";
        let border = format!("border: 5px solid; border-image: {round} 5 fill");
        assert_eq!(at(&format!("height: 160000000px; {border}")), [red; 4]);
    }

    /// E149-M5: the canvas is of the scheme of the root, also that of a frame when the
    /// element it is in has the other one.
    #[test]
    fn a_dark_canvas() {
        let at = |html: &str, x: u32| {
            let base = Url::parse("http://page.test/").unwrap();
            let pm = render_document(html, &base, 200.0, &RouterLoader::new());
            let p = pm.pixel(x, 5).unwrap();
            (p.red(), p.alpha())
        };
        let dark = "<style>:root { color-scheme: dark } body { margin: 0; height: 30px } \
                    iframe { border: 0; width: 100px; height: 20px }</style>";
        assert_eq!(at(dark, 5), (18, 255));
        assert_eq!(at("<style>:root { color-scheme: light dark }</style><p>", 5), (255, 255));
        let light = format!("{dark}<iframe srcdoc='<p>'></iframe>");
        assert_eq!((at(&light, 5), at(&light, 150)), ((255, 255), (18, 255)));
        assert_eq!(at(&format!("{dark}<iframe></iframe>"), 5), (18, 255));
        let same = format!("{dark}<style>iframe {{ background: #505050 }}</style>\
            <iframe srcdoc='<style>:root {{ color-scheme: dark }}</style>'></iframe>");
        assert_eq!(at(&same, 5), (0x50, 255));
    }

    #[test]
    fn opacity_half_black_over_white_is_grey() {
        let html = "<html><head><style>\
            body{margin:0} div{width:50px;height:50px;background:#000000;opacity:0.5}\
            </style></head><body><div></div></body></html>";
        let pm = render_html_cwd(html, 100.0);
        let (r, g, b, _) = px(&pm, 10, 10);
        for ch in [r, g, b] {
            assert!(
                (120..=136).contains(&ch),
                "≈128 mid-grey, got {:?}",
                px(&pm, 10, 10)
            );
        }
    }

    #[test]
    fn nested_opacity_multiplies() {
        // outer opacity 0.5 wrapping inner opacity-0.5 black box over white →
        // effective alpha 0.25 → ≈ (191,191,191).
        let html = "<html><head><style>\
            body{margin:0} \
            #o{opacity:0.5;width:50px;height:50px} \
            #i{opacity:0.5;width:50px;height:50px;background:#000000}\
            </style></head><body><div id='o'><div id='i'></div></div></body></html>";
        let pm = render_html_cwd(html, 100.0);
        let (r, g, b, _) = px(&pm, 10, 10);
        for ch in [r, g, b] {
            assert!((183..=199).contains(&ch), "≈191, got {:?}", px(&pm, 10, 10));
        }
    }

    #[test]
    fn solid_block_no_regression_after_migration() {
        // The pre-M5 solid-background assert must still hold byte-identically.
        let html = "<html><head><style>\
            body{margin:0} div{width:100px;height:50px;background:#ff0000}\
            </style></head><body><div></div></body></html>";
        let pm = render_html_cwd(html, 200.0);
        assert_eq!(px(&pm, 10, 10), (255, 0, 0, 255));
        assert_eq!(px(&pm, 150, 10), (255, 255, 255, 255));
    }

    #[test]
    fn img_intrinsic_render_height_grows() {
        let dir = fixture_dir_with_png();
        // No size attrs → intrinsic 2×2; page height ≥ 2.
        let html = "<html><head><style>body{margin:0} img{display:block}</style></head>\
            <body><img src='px.png'></body></html>";
        let pm = render_html(html, 50.0, &dir);
        assert_eq!(pm.width(), 50);
        assert!(pm.height() >= 2);
        assert_eq!(px(&pm, 0, 0), (255, 0, 0, 255));
    }

    #[test]
    fn rounded_border_no_bg_interior_is_canvas() {
        // Rounded border with NO background: the border must paint only as a
        // ring — the interior shows the white canvas, not the border color.
        let html = "<html><head><style>\
            body{margin:0} div{width:100px;height:100px;\
            border:10px solid #ff0000;border-radius:20px}\
            </style></head><body><div></div></body></html>";
        let pm = render_html_cwd(html, 200.0);
        // center is the canvas (white), NOT the border red.
        assert_eq!(px(&pm, 50, 50), (255, 255, 255, 255));
        // a point inside the border band (y≈5, mid-x) is red.
        assert_eq!(px(&pm, 50, 5), (255, 0, 0, 255));
    }

    #[test]
    fn rounded_border_opaque_bg_interior_is_bg() {
        // Same box but WITH an opaque background: interior is the bg color,
        // the border band is the border color.
        let html = "<html><head><style>\
            body{margin:0} div{width:100px;height:100px;background:#00ff00;\
            border:10px solid #0000ff;border-radius:20px}\
            </style></head><body><div></div></body></html>";
        let pm = render_html_cwd(html, 200.0);
        // interior → green background.
        assert_eq!(px(&pm, 50, 50), (0, 255, 0, 255));
        // border band → blue.
        assert_eq!(px(&pm, 50, 5), (0, 0, 255, 255));
    }

    #[test]
    fn thick_border_on_small_box_no_panic() {
        // 40px border on a 50px box: the inner padding-box is tiny (≈10px) and
        // the inset corner radii clamp to ≥0 — must render without panicking
        // and the box is essentially all border color.
        let html = "<html><head><style>\
            body{margin:0} div{width:50px;height:50px;\
            border:40px solid #ff0000;border-radius:20px}\
            </style></head><body><div></div></body></html>";
        let pm = render_html_cwd(html, 200.0);
        // a point well inside the border band is red.
        assert_eq!(px(&pm, 65, 10), (255, 0, 0, 255));
    }

    // --- E3-M3: data: URLs + caching + UTF-8 robustness ---

    /// Base64 of a 2×2 PNG (TL red, TR green, BL blue, BR white).
    fn png_2x2_base64() -> String {
        use base64::engine::general_purpose::STANDARD;
        use base64::Engine as _;
        let mut img = image::RgbaImage::new(2, 2);
        img.put_pixel(0, 0, image::Rgba([255, 0, 0, 255]));
        img.put_pixel(1, 0, image::Rgba([0, 255, 0, 255]));
        img.put_pixel(0, 1, image::Rgba([0, 0, 255, 255]));
        img.put_pixel(1, 1, image::Rgba([255, 255, 255, 255]));
        let mut buf = std::io::Cursor::new(Vec::new());
        img.write_to(&mut buf, image::ImageFormat::Png).unwrap();
        STANDARD.encode(buf.into_inner())
    }

    /// A `data:` document base. Relative sub-resources can't resolve against it,
    /// but absolute `data:` sub-resources (our case) join fine.
    fn data_base() -> Url {
        Url::parse("data:text/html,doc").unwrap()
    }

    #[test]
    fn data_img_renders_pixels() {
        let b64 = png_2x2_base64();
        let html = format!(
            "<html><head><style>body{{margin:0}} img{{display:block}}</style></head>\
             <body><img src='data:image/png;base64,{b64}' width='4' height='4'></body></html>"
        );
        let pm = render_document(&html, &data_base(), 50.0, &RouterLoader::new());
        assert_eq!(px(&pm, 0, 0), (255, 0, 0, 255)); // TL red
        assert_eq!(px(&pm, 3, 0), (0, 255, 0, 255)); // TR green
        assert_eq!(px(&pm, 0, 3), (0, 0, 255, 255)); // BL blue
        assert_eq!(px(&pm, 3, 3), (255, 255, 255, 255)); // BR white
    }

    /// Base64 of a solid 4×4 red PNG (E49-M3 background-position fixture).
    fn png_4x4_red_base64() -> String {
        use base64::engine::general_purpose::STANDARD;
        use base64::Engine as _;
        let mut img = image::RgbaImage::new(4, 4);
        for p in img.pixels_mut() {
            *p = image::Rgba([255, 0, 0, 255]);
        }
        let mut buf = std::io::Cursor::new(Vec::new());
        img.write_to(&mut buf, image::ImageFormat::Png).unwrap();
        STANDARD.encode(buf.into_inner())
    }

    // E49-M3: `background-position: bottom right; background-repeat: no-repeat`
    // puts the (smaller) image in the bottom-right corner of the box, not both
    // edges on the x axis.
    #[test]
    fn bg_position_bottom_right() {
        let b64 = png_4x4_red_base64();
        let html = format!(
            "<html><head><style>body{{margin:0}} \
             div{{width:40px;height:40px;\
             background-image:url('data:image/png;base64,{b64}');\
             background-repeat:no-repeat;background-position:bottom right}}</style></head>\
             <body><div></div></body></html>"
        );
        let pm = render_document(&html, &data_base(), 50.0, &RouterLoader::new());
        // bottom-right corner → red image (box 40, image 4 → image at x,y in 36..40).
        assert_eq!(px(&pm, 38, 38), (255, 0, 0, 255), "image at bottom-right");
        // top-left corner → bare box (white), image is NOT there.
        assert_eq!(px(&pm, 2, 2), (255, 255, 255, 255), "no image at top-left");
        // top-right corner → also bare (image is not on the x edge only).
        assert_eq!(px(&pm, 38, 2), (255, 255, 255, 255), "no image at top-right");
    }

    #[test]
    fn data_css_link_applies_plain() {
        let html = "<html><head>\
            <link rel='stylesheet' href='data:text/css,p{color:blue}'>\
            </head><body><p>hi</p></body></html>";
        let pm = render_document(html, &data_base(), 200.0, &RouterLoader::new());
        assert!(
            has_color(&pm, |r, g, b| b > 120 && r < 80 && g < 80),
            "expected blue text"
        );
    }

    /// E151-M5: a sheet applies when the `media` of its element matches.
    #[test]
    fn a_sheet_for_print_does_not_apply() {
        let green = |media: &str| {
            let html = format!(
                "<style>p{{background:lime}}</style>\
                 <link rel='stylesheet' media='{media}' href='data:text/css,p{{background:red}}'>\
                 <style media='{media}'>p{{background:red}}</style><p>hi</p>"
            );
            let pm = render_document(&html, &data_base(), 200.0, &RouterLoader::new());
            px(&pm, 100, 20) == (0, 255, 0, 255)
        };
        assert!(green("print") && green("screen and (max-width: 100px)"));
        assert!(!green("") && !green("all") && !green("(max-width: 300px)"));
    }

    #[test]
    fn data_css_link_applies_base64() {
        use base64::engine::general_purpose::STANDARD;
        use base64::Engine as _;
        let b64 = STANDARD.encode("p{color:blue}");
        let html = format!(
            "<html><head>\
             <link rel='stylesheet' href='data:text/css;base64,{b64}'>\
             </head><body><p>hi</p></body></html>"
        );
        let pm = render_document(&html, &data_base(), 200.0, &RouterLoader::new());
        assert!(
            has_color(&pm, |r, g, b| b > 120 && r < 80 && g < 80),
            "expected blue text"
        );
    }

    #[test]
    fn malformed_data_subresources_no_panic() {
        // A bad-base64 data: image and a no-comma data: link are both skipped;
        // the page still renders with the inline green style.
        let html = "<html><head>\
            <link rel='stylesheet' href='data:text/plain'>\
            <style>p{color:green}</style>\
            </head><body>\
            <p>hi</p>\
            <img src='data:image/png;base64,@@@' width='10' height='10'>\
            </body></html>";
        let pm = render_document(html, &data_base(), 200.0, &RouterLoader::new());
        assert!(
            has_color(&pm, |r, g, b| g > 120 && r < 80 && b < 80),
            "green text present"
        );
    }

    #[test]
    fn invalid_utf8_css_is_lossy_no_panic() {
        // CSS bytes with an invalid UTF-8 tail; from_utf8_lossy must not panic.
        struct Bad;
        impl ResourceLoader for Bad {
            fn fetch(&self, url: &Url) -> Result<starfish_net::Resource, LoadError> {
                Ok(starfish_net::Resource {
                    bytes: b"p{color:green}\xFF\xFE".to_vec(),
                    content_type: Some("text/css".into()),
                    final_url: Some(url.clone()),
                    headers: Vec::new(),
                })
            }
        }
        let base = Url::parse("file:///x/index.html").unwrap();
        let html = "<html><head>\
            <link rel='stylesheet' href='theme.css'>\
            </head><body><p>hi</p></body></html>";
        let pm = render_document(html, &base, 200.0, &Bad);
        // The valid prefix parsed → green text; no panic on the invalid tail.
        assert!(
            has_color(&pm, |r, g, b| g > 120 && r < 80 && b < 80),
            "green text present"
        );
    }

    /// A loader serving a fixed CSS body, counting fetches via a shared `Cell`
    /// the test still holds (so we can read the count after the cache wraps it).
    struct CountingCss {
        hits: std::rc::Rc<std::cell::Cell<u32>>,
    }
    impl ResourceLoader for CountingCss {
        fn fetch(&self, url: &Url) -> Result<starfish_net::Resource, LoadError> {
            self.hits.set(self.hits.get() + 1);
            Ok(starfish_net::Resource {
                bytes: b"p{color:blue}".to_vec(),
                content_type: Some("text/css".into()),
                final_url: Some(url.clone()),
                headers: Vec::new(),
            })
        }
    }

    #[test]
    fn repeated_linked_css_fetched_once_via_cache() {
        let base = Url::parse("file:///x/index.html").unwrap();
        let html = "<html><head>\
            <link rel='stylesheet' href='theme.css'>\
            <link rel='stylesheet' href='theme.css'>\
            </head><body><p>hi</p></body></html>";
        let hits = std::rc::Rc::new(std::cell::Cell::new(0));
        let loader = CachingLoader::new(CountingCss { hits: hits.clone() });
        let pm = render_document(html, &base, 200.0, &loader);
        // Style still applies (blue text).
        assert!(
            has_color(&pm, |r, g, b| b > 120 && r < 80 && g < 80),
            "blue text present"
        );
        // The same CSS URL was fetched exactly once despite two <link>s.
        assert_eq!(hits.get(), 1, "css fetched once");
    }

    #[test]
    fn huge_box_shadow_blur_does_not_panic() {
        // An absurd blur radius must not overflow the box-blur accumulation
        // (panic in debug) nor hang; the render completes and stays bounded.
        let html = "<html><head><style>\
            body{margin:0} #w{height:120px} \
            #b{width:50px;height:50px;background:#ffffff;\
            box-shadow:0 0 99999999px #000000}\
            </style></head><body><div id='w'><div id='b'></div></div></body></html>";
        let start = std::time::Instant::now();
        let pm = render_html_cwd(html, 120.0);
        assert!(
            start.elapsed().as_secs() < 5,
            "huge-blur shadow render hung ({:?})",
            start.elapsed()
        );
        assert_eq!(pm.width(), 120);
        assert!(pm.height() >= 1 && pm.height() <= MAX_DIMENSION);
    }

    // --- E4-M1: JS phase is render-transparent + non-fatal ---

    #[test]
    fn script_page_renders_identically_to_no_script() {
        // Two HTMLs differing only by an added <script> in <head>: in M1 the
        // script has no DOM effect, so both render to identical pixmap bytes.
        let base = "<html><head><style>\
            body{margin:0} div{width:100px;height:50px;background:#ff0000}\
            </style></head><body><div></div></body></html>";
        let with_script = "<html><head><style>\
            body{margin:0} div{width:100px;height:50px;background:#ff0000}\
            </style><script>console.log('x')</script></head><body><div></div></body></html>";
        let dir = e3_dir();
        let no_js = render_document(base, &base_in(&dir), 200.0, &LocalLoader);
        let with_js = render_document(with_script, &base_in(&dir), 200.0, &LocalLoader);
        assert_eq!(
            no_js.data(),
            with_js.data(),
            "JS phase must be render-transparent"
        );
    }

    #[test]
    fn throwing_script_does_not_break_rendering() {
        let dir = e3_dir();
        let html = "<html><head><style>\
            body{margin:0} div{width:100px;height:50px;background:#ff0000}\
            </style><script>throw 1</script></head><body><div></div></body></html>";
        let pm = render_document(html, &base_in(&dir), 200.0, &LocalLoader);
        // Page still renders: the red block pixel is red (no panic, no blank page).
        assert_eq!(px(&pm, 10, 10), (255, 0, 0, 255));
    }

    #[test]
    fn no_script_page_zero_overhead_regression() {
        // The script-free path takes the early return (no Boa Context) and must
        // render byte-identically to the pre-E4 baseline assert.
        let html = "<html><head><style>\
            body{margin:0} div{width:100px;height:50px;background:#ff0000}\
            </style></head><body><div></div></body></html>";
        let pm = render_html_cwd(html, 200.0);
        assert_eq!(px(&pm, 10, 10), (255, 0, 0, 255));
        assert_eq!(px(&pm, 150, 10), (255, 255, 255, 255));
    }

    // --- E4-M2: DOM mutations + inline style are visible in the render ---

    /// Scan the whole frame for any pixel matching `pred`.
    fn any_pixel(pm: &Pixmap, pred: impl Fn(u8, u8, u8) -> bool) -> bool {
        for y in 0..pm.height() {
            for x in 0..pm.width() {
                let (r, g, b, _) = px(pm, x, y);
                if pred(r, g, b) {
                    return true;
                }
            }
        }
        false
    }

    #[cfg(feature = "js")] // E104-M5
    #[test]
    fn script_inline_style_recolors_box() {
        // A script sets style.background to green; the box must paint green.
        let dir = e3_dir();
        let html = "<html><head><style>\
            body{margin:0} #x{width:100px;height:50px;background:#ff0000}\
            </style></head><body><div id='x'></div>\
            <script>document.getElementById('x').style.background='#00ff00'</script>\
            </body></html>";
        let pm = render_document(html, &base_in(&dir), 200.0, &LocalLoader);
        // Box top-left is now green (inline style beat the author red).
        assert_eq!(px(&pm, 5, 5), (0, 255, 0, 255));
        assert!(
            !any_pixel(&pm, |r, g, b| r > 200 && g < 80 && b < 80),
            "no red left"
        );
    }

    #[cfg(feature = "js")] // E104-M5
    #[test]
    fn script_set_class_triggers_author_rule() {
        // setAttribute('class','hot') makes the author `.hot{background}` apply.
        let dir = e3_dir();
        let html = "<html><head><style>\
            body{margin:0} div{width:100px;height:50px;background:#ffffff}\
            .hot{background:#0000ff}\
            </style></head><body><div id='x'></div>\
            <script>document.getElementById('x').setAttribute('class','hot')</script>\
            </body></html>";
        let pm = render_document(html, &base_in(&dir), 200.0, &LocalLoader);
        assert_eq!(px(&pm, 5, 5), (0, 0, 255, 255));
    }

    #[cfg(feature = "js")] // E104-M5
    #[test]
    fn script_creates_visible_box() {
        // createElement + appendChild a styled block → it appears in the render.
        let dir = e3_dir();
        let html = "<html><head><style>\
            body{margin:0} .added{width:100px;height:40px;background:#00ff00}\
            </style></head><body><div id='root'></div>\
            <script>var c=document.createElement('div');\
            c.setAttribute('class','added');\
            document.getElementById('root').appendChild(c)</script>\
            </body></html>";
        let pm = render_document(html, &base_in(&dir), 200.0, &LocalLoader);
        assert!(
            any_pixel(&pm, |r, g, b| r < 80 && g > 200 && b < 80),
            "added green box"
        );
    }

    #[test]
    fn no_op_script_renders_identically_to_no_script() {
        // A script that reads but does not mutate the DOM must render byte-for-
        // byte identically to the same page without the script (no regression).
        let base = "<html><head><style>\
            body{margin:0} div{width:80px;height:30px;background:#123456}\
            </style></head><body><div></div></body></html>";
        let with_script = "<html><head><style>\
            body{margin:0} div{width:80px;height:30px;background:#123456}\
            </style><script>var _=document.body;\
            document.querySelectorAll('div').length</script>\
            </head><body><div></div></body></html>";
        let dir = e3_dir();
        let no_js = render_document(base, &base_in(&dir), 150.0, &LocalLoader);
        let with_js = render_document(with_script, &base_in(&dir), 150.0, &LocalLoader);
        assert_eq!(
            no_js.data(),
            with_js.data(),
            "read-only DOM access must not change pixels"
        );
    }

    // --- E4-M3: timer / event-driven mutations are visible in the render ---

    #[cfg(feature = "js")] // E104-M5
    #[test]
    fn set_timeout_recolors_box_before_paint() {
        // A setTimeout(5ms) callback recolors the box; the bounded virtual-time
        // drain runs it before paint, so the rendered pixel is orange.
        let dir = e3_dir();
        let html = "<html><head><style>\
            body{margin:0} #x{width:100px;height:50px;background:#ff0000}\
            </style></head><body><div id='x'></div>\
            <script>setTimeout(function(){\
              document.getElementById('x').style.background='#ff8800'; }, 5)</script>\
            </body></html>";
        let pm = render_document(html, &base_in(&dir), 200.0, &LocalLoader);
        // #ff8800 orange at the box top-left; the author red is gone.
        assert_eq!(px(&pm, 5, 5), (255, 136, 0, 255));
        assert!(
            !any_pixel(&pm, |r, g, b| r > 200 && g < 80 && b < 80),
            "no red left"
        );
    }

    #[cfg(feature = "js")] // E104-M5
    #[test]
    fn window_load_listener_appends_box() {
        // A `load` listener appends a styled box → it appears in the render.
        let dir = e3_dir();
        let html = "<html><head><style>\
            body{margin:0} .added{width:100px;height:40px;background:#00ff00}\
            </style></head><body><div id='root'></div>\
            <script>window.addEventListener('load', function(){\
              var c=document.createElement('div'); c.setAttribute('class','added');\
              document.getElementById('root').appendChild(c); });</script>\
            </body></html>";
        let pm = render_document(html, &base_in(&dir), 200.0, &LocalLoader);
        assert!(
            any_pixel(&pm, |r, g, b| r < 80 && g > 200 && b < 80),
            "load-appended green box"
        );
    }

    // --- E8-M1: innerHTML / insertAdjacentHTML / script-injected <style> visible
    //     in the render. Markup goes in JS strings as `\x3c`/`\x3e` because the
    //     M1 parser has no <script> rawtext mode (a literal `<` truncates source).

    #[cfg(feature = "js")] // E104-M5
    #[test]
    fn script_inner_html_renders_new_content() {
        let dir = e3_dir();
        let html = "<html><head><style>body{margin:0}</style></head>\
            <body><div id='app'></div>\
            <script>document.getElementById('app').innerHTML=\
              '\\x3cdiv style=\"width:100px;height:40px;background:#00ff00\"\\x3e\\x3c/div\\x3e';\
            </script></body></html>";
        let pm = render_document(html, &base_in(&dir), 200.0, &LocalLoader);
        assert!(
            any_pixel(&pm, |r, g, b| r < 80 && g > 200 && b < 80),
            "innerHTML-built green box must render"
        );
    }

    #[cfg(feature = "js")] // E104-M5
    #[test]
    fn script_insert_adjacent_html_adds_box() {
        let dir = e3_dir();
        let html = "<html><head><style>body{margin:0}</style></head>\
            <body><div id='c'></div>\
            <script>document.getElementById('c').insertAdjacentHTML('beforeend',\
              '\\x3cdiv style=\"background:#00ff00;width:50px;height:50px\"\\x3e\\x3c/div\\x3e');\
            </script></body></html>";
        let pm = render_document(html, &base_in(&dir), 200.0, &LocalLoader);
        assert!(
            any_pixel(&pm, |r, g, b| r < 80 && g > 200 && b < 80),
            "insertAdjacentHTML green box must render"
        );
    }

    #[cfg(feature = "js")] // E104-M5
    #[test]
    fn script_injected_style_affects_render() {
        // A script builds a <style> node and appends it; the post-script
        // re-collect (§6.2) must honor it → the <p> paints blue. (createElement
        // is used instead of innerHTML because a fragment-parsed <style> lands in
        // the throwaway <head>, which the body-child graft does not lift.)
        let dir = e3_dir();
        let html = "<html><head><style>body{margin:0}</style></head>\
            <body><p>hi</p>\
            <script>var s=document.createElement('style');\
              s.textContent='p{color:blue}';\
              document.getElementsByTagName('head')[0].appendChild(s);</script>\
            </body></html>";
        let pm = render_document(html, &base_in(&dir), 200.0, &LocalLoader);
        assert!(
            has_color(&pm, |r, g, b| b > 120 && r < 80 && g < 80),
            "script-injected <style> must color the <p> blue"
        );
    }

    // --- E5-M3: 2D transforms (font-independent pixel sampling) ---

    /// Render a single `#d` box with the given CSS rules on a white 200×200
    /// canvas. `#d` is absolutely positioned at (0,0) so transforms that move
    /// pixels off the box's flow rect still land on the 200px-tall canvas (a
    /// `#spacer` forces the page height; transforms are paint-only and don't
    /// grow the canvas themselves).
    fn render_box(rules: &str) -> Pixmap {
        let html = format!(
            "<html><head><style>body{{margin:0}} \
             #d{{position:absolute;top:0;left:0;{rules}}} \
             #spacer{{width:1px;height:200px}}</style></head>\
             <body><div id='d'></div><div id='spacer'></div></body></html>"
        );
        render_html_cwd(&html, 200.0)
    }

    fn is_red(p: (u8, u8, u8, u8)) -> bool {
        p.0 > 200 && p.1 < 80 && p.2 < 80
    }
    fn is_white(p: (u8, u8, u8, u8)) -> bool {
        p.0 > 240 && p.1 > 240 && p.2 > 240
    }

    #[test]
    fn transform_translate_moves_pixels() {
        let pm =
            render_box("width:40px;height:40px;background:#ff0000;transform:translate(50px,30px)");
        // original top-left region is now white (box moved away).
        assert!(
            is_white(px(&pm, 5, 5)),
            "origin cleared: {:?}",
            px(&pm, 5, 5)
        );
        // shifted center (50+20, 30+20) = (70,50) is red.
        assert!(
            is_red(px(&pm, 70, 50)),
            "shifted center red: {:?}",
            px(&pm, 70, 50)
        );
    }

    #[test]
    fn transform_scale_about_center() {
        // 40x40 box at (0,0), origin center (20,20). scale(2) → covers (-20,-20)..(60,60).
        let pm = render_box("width:40px;height:40px;background:#ff0000;transform:scale(2)");
        // (2,2) was white pre-scale (inside the box only after doubling) → red.
        assert!(
            is_red(px(&pm, 2, 2)),
            "scaled box covers (2,2): {:?}",
            px(&pm, 2, 2)
        );
        // a pixel near (55,55) inside the doubled box → red.
        assert!(
            is_red(px(&pm, 55, 55)),
            "doubled extent: {:?}",
            px(&pm, 55, 55)
        );
        // far pixel well outside → white.
        assert!(
            is_white(px(&pm, 120, 120)),
            "outside doubled box: {:?}",
            px(&pm, 120, 120)
        );
    }

    #[test]
    fn transform_rotate_90_about_center() {
        // 80x20 box at (0,0), origin center (40,10). rotate(90deg) → 20x80 vertical
        // strip centered at (40,10): x in [30,50], y in [-30,50].
        let pm = render_box("width:80px;height:20px;background:#ff0000;transform:rotate(90deg)");
        // red only post-rotation (on the vertical strip).
        assert!(
            is_red(px(&pm, 40, 45)),
            "vertical strip: {:?}",
            px(&pm, 40, 45)
        );
        // red only pre-rotation (off the strip after rotation) → white.
        assert!(
            is_white(px(&pm, 70, 10)),
            "off strip cleared: {:?}",
            px(&pm, 70, 10)
        );
    }

    #[test]
    fn transform_origin_pivot_differs_from_center() {
        // 80x20 box rotated 90deg (clockwise). Center pivot (40,10): the box maps
        // to a vertical strip x in [30,50], y in [-30,50] (clipped to y>=0), so
        // (40,30) is red. Corner pivot (0,0): point (x,y) -> (-y, x), so the strip
        // lands at x in [-20,0] (off-canvas left) -> (40,30) is white. Distinguishes.
        let corner = render_box(
            "width:80px;height:20px;background:#ff0000;transform:rotate(90deg);transform-origin:0 0",
        );
        let center =
            render_box("width:80px;height:20px;background:#ff0000;transform:rotate(90deg)");
        assert!(
            is_red(px(&center, 40, 30)),
            "center pivot covers (40,30): {:?}",
            px(&center, 40, 30)
        );
        assert!(
            is_white(px(&corner, 40, 30)),
            "corner pivot misses (40,30): {:?}",
            px(&corner, 40, 30)
        );
    }

    #[test]
    fn transform_skewx_shifts() {
        // skewX shears the box rightward proportional to y (about origin center).
        // 40x40 box, origin center (20,20): at y=35 the shift is tan(30)*(35-20)
        // ~= 8.7, so content reaches x ~= 48 (past the un-skewed right edge 40).
        let pm = render_box("width:40px;height:40px;background:#ff0000;transform:skewX(30deg)");
        assert!(
            is_red(px(&pm, 45, 35)),
            "sheared right at bottom: {:?}",
            px(&pm, 45, 35)
        );
        // The opposite (top-left) corner is sheared LEFT, leaving (2,38) ... actually
        // the top is sheared left; the bottom-left interior near x=2,y=2 is sheared
        // left off the box -> white. Sample the un-sheared upper-left far corner.
        assert!(
            is_white(px(&pm, 2, 38)),
            "lower-left sheared away: {:?}",
            px(&pm, 2, 38)
        );
    }

    #[test]
    fn transform_matrix_equals_translatex() {
        // matrix(1,0,0,1,30,0) ≡ translateX(30px).
        let m =
            render_box("width:40px;height:40px;background:#ff0000;transform:matrix(1,0,0,1,30,0)");
        let t = render_box("width:40px;height:40px;background:#ff0000;transform:translateX(30px)");
        // both: red at (50,20), white at the cleared origin (5,5).
        assert!(
            is_red(px(&m, 50, 20)) && is_red(px(&t, 50, 20)),
            "both shifted red"
        );
        assert!(
            is_white(px(&m, 5, 5)) && is_white(px(&t, 5, 5)),
            "both cleared origin"
        );
    }

    #[test]
    fn transform_composition_order_matters() {
        // translate(40px,0) rotate(90deg) vs rotate(90deg) translate(40px,0) land
        // the box differently. Sample a pixel that distinguishes them.
        let tr = render_box(
            "width:40px;height:20px;background:#ff0000;transform:translate(40px,0) rotate(90deg)",
        );
        let rt = render_box(
            "width:40px;height:20px;background:#ff0000;transform:rotate(90deg) translate(40px,0)",
        );
        // The two renders differ somewhere in the relevant region.
        let mut differ = false;
        for y in 0..120u32 {
            for x in 0..120u32 {
                if is_red(px(&tr, x, y)) != is_red(px(&rt, x, y)) {
                    differ = true;
                }
            }
        }
        assert!(differ, "composition order should change the result");
    }

    #[test]
    fn transform_does_not_affect_layout() {
        // #a transformed, #b a normal sibling. #b's green bg must paint at its
        // untransformed flow position (y in [40,60)).
        let html = "<html><head><style>body{margin:0} \
            #a{width:100px;height:40px;background:#ff0000;transform:translate(80px,0)} \
            #b{width:100px;height:20px;background:#00ff00}</style></head>\
            <body><div id='a'></div><div id='b'></div></body></html>";
        let pm = render_html_cwd(html, 200.0);
        // #b green at (10,50) — its normal position, unaffected by #a's transform.
        let p = px(&pm, 10, 50);
        assert!(
            p.1 > 200 && p.0 < 80 && p.2 < 80,
            "sibling at flow position: {p:?}"
        );
    }

    #[test]
    fn transform_with_opacity_half_blends() {
        // black box, opacity 0.5, translated; over white → ~ (128,128,128).
        let pm = render_box(
            "width:40px;height:40px;background:#000000;opacity:0.5;transform:translate(50px,50px)",
        );
        let p = px(&pm, 70, 70); // (50+20,50+20) translated center
        assert!(
            (110..=145).contains(&p.0) && (110..=145).contains(&p.1) && (110..=145).contains(&p.2),
            "half-blended grey: {p:?}"
        );
    }

    #[test]
    fn no_transform_render_byte_identical() {
        // A box with no transform must render byte-for-byte the same as before
        // (no layer, fast path). Compare a transform:none render to a plain one.
        let plain = render_box("width:60px;height:40px;background:#0000ff");
        let none = render_box("width:60px;height:40px;background:#0000ff;transform:none");
        assert_eq!(
            plain.data(),
            none.data(),
            "transform:none must be byte-identical"
        );
    }

    #[test]
    fn degenerate_scale_zero_no_panic() {
        // scale(0) collapses the box to nothing; must not panic and paints nothing.
        let pm = render_box("width:40px;height:40px;background:#ff0000;transform:scale(0)");
        // no red anywhere.
        assert!(
            !any_pixel(&pm, |r, g, b| r > 200 && g < 80 && b < 80),
            "scale(0) paints nothing"
        );
    }

    #[test]
    fn rotated_translated_box_renders_tilted() {
        // VISUAL: a rotated + translated colored box renders as a tilted shape.
        let pm = render_box(
            "width:60px;height:30px;background:#3366cc;transform:translate(40px,40px) rotate(25deg)",
        );
        // the blue box is present somewhere offset from the origin.
        assert!(
            any_pixel(&pm, |r, g, b| (40..=80).contains(&r)
                && (90..=130).contains(&g)
                && b > 180),
            "tilted blue box present"
        );
        // the untransformed origin region (0,0) is white (box moved away).
        assert!(
            is_white(px(&pm, 2, 2)),
            "origin cleared: {:?}",
            px(&pm, 2, 2)
        );
    }

    // --- E16-M3: radial gradient, outline, text-shadow (pixel) ---

    #[test]
    fn radial_gradient_center_differs_from_corner() {
        // A red→blue radial: center is ~red, the far corner is ~blue.
        let pm =
            render_box("width:100px;height:100px;background:radial-gradient(#ff0000, #0000ff)");
        let center = px(&pm, 50, 50);
        let corner = px(&pm, 1, 1);
        assert!(center.0 > center.2, "center reddish: {center:?}");
        assert!(corner.2 > corner.0, "corner bluish: {corner:?}");
    }

    #[test]
    fn outline_draws_pixels_outside_border_box() {
        // 40x40 box at (0,0) with a 4px red outline + 2px offset. The outline frame
        // sits OUTSIDE the border box (x/y >= 40 region near the bottom-right),
        // while the box interior stays white (no background).
        let pm = render_box("width:40px;height:40px;outline:4px solid #ff0000;outline-offset:2px");
        // Inside the box (no bg) → white.
        assert!(
            is_white(px(&pm, 20, 20)),
            "box interior white: {:?}",
            px(&pm, 20, 20)
        );
        // The outline ring is at offset 2 + width 4 outside the 40px box: around
        // x in [44,48) on the right edge band. Sample a point on the right stroke.
        let on_ring = (42..48).any(|x| is_red(px(&pm, x, 20)));
        assert!(on_ring, "outline drawn outside the border box");
    }

    #[test]
    fn text_shadow_draws_offset_shadow_pixels() {
        // A blue text-shadow offset far from black glyphs: the shadow color (blue)
        // appears, distinct from the black glyph color.
        let html = "<html><head><style>body{margin:0} \
            p{margin:0;color:#000000;font-size:40px;text-shadow:20px 20px #0000ff}\
            </style></head><body><p>I</p></body></html>";
        let pm = render_html_cwd(html, 200.0);
        // Somewhere on the canvas there is a bluish (shadow) pixel.
        assert!(
            any_pixel(&pm, |r, g, b| b > 150 && r < 120 && g < 120),
            "expected blue shadow pixels"
        );
    }

    // --- E6-M1: font matching drives layout + paint (deterministic, vendored) ---

    /// The content width of the first TextRun fragment matching `t`, laid out
    /// deterministically with the vendored-only FontDb.
    fn text_run_width(html: &str, css: &str, t: &str) -> f32 {
        use starfish_layout::BoxKind;
        let doc = starfish_html::parse(html);
        let sheet = starfish_css::parse_stylesheet(css);
        let styled = starfish_style::style_tree(&doc, &[sheet]);
        let fonts = FontDb::vendored_only();
        let images = ImageStore::new(Url::parse("file:///").unwrap(), &LocalLoader);
        let root = layout(&doc, &styled, 800.0, &FontMeasurer(&fonts), &images);
        fn find(b: &LayoutBox, t: &str) -> Option<f32> {
            if b.kind() == BoxKind::TextRun && b.text() == Some(t) {
                return Some(b.dimensions().content.width);
            }
            for c in b.children() {
                if let Some(w) = find(c, t) {
                    return Some(w);
                }
            }
            None
        }
        find(&root, t).unwrap_or_else(|| panic!("no text run {t:?}"))
    }

    #[test]
    fn monospace_run_measures_differently_from_sans() {
        // Same string + size; mono vs sans resolve to distinct faces, so the
        // measured (laid-out) text-run width differs — proving real metrics drive
        // line breaking, not a fixed 0.5*size approximation.
        let mono = text_run_width(
            "<html><body><p>Illili</p></body></html>",
            "body{margin:0} p{margin:0;font-family:monospace;font-size:16px}",
            "Illili",
        );
        let sans = text_run_width(
            "<html><body><p>Illili</p></body></html>",
            "body{margin:0} p{margin:0;font-family:sans-serif;font-size:16px}",
            "Illili",
        );
        assert!(mono > 0.0 && sans > 0.0);
        assert_ne!(mono, sans, "mono {mono} vs sans {sans} widths differ");
    }

    /// Render a one-line `<p>` with the given CSS to a vendored-only pixmap.
    fn render_vendored(html: &str) -> Pixmap {
        let doc = starfish_html::parse(html);
        let author = collect_author_sheets(&doc, &Url::parse("file:///").unwrap(), &LocalLoader);
        let styled = starfish_style::style_tree(&doc, &author);
        let fonts = FontDb::vendored_only();
        let images = ImageStore::new(Url::parse("file:///").unwrap(), &LocalLoader);
        let root = layout(&doc, &styled, 440.0, &FontMeasurer(&fonts), &images);
        let h = clamp_dimension(root.dimensions().margin_box().height);
        paint(&root, &styled, &fonts, &images, &doc, 440, h)
    }

    #[test]
    fn distinct_faces_render_and_no_regression() {
        // A page with sans / serif / monospace / bold / italic lines renders with
        // visibly distinct faces. We assert each line drew glyphs (non-white
        // pixels) and that mono vs sans widths differ (distinct faces drove
        // layout). No exact-pixel / system-font dependence.
        let html = "<html><head><style>\
            body{margin:0;color:#000000;font-size:20px} \
            p{margin:0} \
            .sans{font-family:sans-serif} \
            .serif{font-family:serif} \
            .mono{font-family:monospace} \
            .bold{font-weight:700} \
            .ital{font-family:'Liberation Serif';font-style:italic}\
            </style></head><body>\
            <p class='sans'>The quick brown fox</p>\
            <p class='serif'>The quick brown fox</p>\
            <p class='mono'>The quick brown fox</p>\
            <p class='bold'>The quick brown fox</p>\
            <p class='ital'>The quick brown fox</p>\
            </body></html>";
        let pm = render_vendored(html);
        // At least some glyph pixels were drawn somewhere on the page.
        assert!(
            any_pixel(&pm, |r, g, b| (r, g, b) != (255, 255, 255)),
            "expected rendered glyph pixels"
        );
        // mono vs sans widths differ for the same string.
        let css = "body{margin:0} p{margin:0;font-size:20px}";
        let mono = text_run_width(
            "<html><body><p>The</p></body></html>",
            &format!("{css} p{{font-family:monospace;font-size:20px}}"),
            "The",
        );
        let sans = text_run_width(
            "<html><body><p>The</p></body></html>",
            &format!("{css} p{{font-family:sans-serif;font-size:20px}}"),
            "The",
        );
        assert_ne!(mono, sans, "mono and sans render at different widths");
    }

    #[test]
    fn ordinary_page_still_renders_text() {
        // NO-REGRESSION: a plain default-font paragraph still draws glyphs.
        let pm = render_vendored(
            "<html><head><style>body{margin:0;color:#000000;font-size:20px}</style></head>\
             <body><p>Hello world</p></body></html>",
        );
        let mut found = false;
        'scan: for y in 0..pm.height().min(40) {
            for x in 0..pm.width().min(200) {
                if px(&pm, x, y) != (255, 255, 255, 255) {
                    found = true;
                    break 'scan;
                }
            }
        }
        assert!(found, "expected glyph pixels in an ordinary page");
    }

    /// E108-M8: fixed boxes stay in the window, sticky ones in it and in their
    /// containing block; `render_changed_into` repaints just what that changes.
    #[test]
    fn fixed_and_sticky_boxes_stay_in_the_window() {
        let html = "<style>*{margin:0}div{height:20px;width:10px}#f{position:fixed;top:0;background:red}\
            #s{position:sticky;top:30px;margin-left:20px;background:lime}section{height:200px}\
            #b{position:sticky;bottom:0;margin-left:40px;background:blue}#o{overflow:auto;height:60px}\
            #i{position:sticky;top:0;margin-left:60px;background:aqua}</style>\
            <div id=f></div><section><div id=s></div></section>\
            <section id=o><div id=i></div><p style='height:300px'></p></section>\
            <section></section><section><p style='height:150px'></p><div id=b></div></section>";
        let base = Url::parse("about:blank").unwrap();
        let prefs = MediaPrefs { height: Some(100.0), ..Default::default() };
        let mut page = Page::load(html, &base, 100.0, &LocalLoader, prefs);
        let (mut shown, info) = page.render(100.0, 0.0);
        assert_eq!(shown.height(), 660);
        // The first and last row of each colour, at the x of its box.
        let rows = |p: &Pixmap, x: u32| {
            let is = |y: &u32| p.pixel(x, *y).unwrap().demultiply() != p.pixel(80, *y).unwrap().demultiply();
            let on = (0..p.height()).filter(is).collect::<Vec<u32>>();
            Some((*on.first()?, *on.last()?))
        };
        let all = |p: &Pixmap| [5, 25, 45, 65].map(|x| rows(p, x));
        assert_eq!(all(&shown), [Some((0, 19)), Some((30, 49)), Some((460, 479)), Some((200, 219))]);
        let hit = |info: &PageInfo, n: &str| {
            let n = svg_filter::find_by_id(page.document(), n).unwrap();
            info.hit.iter().find(|h| h.1 == n).unwrap().0.y
        };
        assert_eq!(hit(&info, "f"), 0.0);
        for (y, want) in [(50.0, [50, 80, 460, 200]), (190.0, [190, 180, 460, 200]), (470.0, [470, 180, 550, 200])] {
            assert!(page.scroll_to(y));
            let info = page.render_changed_into(100.0, 0.0, Some(0..660), &mut shown).expect("it changed");
            assert_eq!(all(&shown), want.map(|y| Some((y, y + 19))), "at {y}");
            assert_eq!(all(&page.render(100.0, 0.0).0), all(&shown));
            let n = svg_filter::find_by_id(page.document(), "f").unwrap();
            assert_eq!(info.hit.iter().find(|h| h.1 == n).unwrap().0.y, y);
        }
        assert!(!page.scroll_to(470.0));
        let o = svg_filter::find_by_id(page.document(), "o").unwrap();
        assert!(page.scroll_by(o, 0.0, 100.0));
        assert_eq!(rows(&page.render(100.0, 0.0).0, 65), Some((200, 219)), "it stays in its scroller");
        page.scroll_to(0.0);
        assert_eq!(rows(&page.render(100.0, 0.0).0, 25), Some((30, 49)), "and the layout is as it was");
    }

    /// E225: a page is painted again with the styles for how it is scrolled.
    #[test]
    fn styles_go_by_the_scrolling() {
        let html = "<style>*{margin:0}html{container:r/scroll-state}section{height:300px}\
            #s{position:sticky;top:0;height:20px;container-type:scroll-state}b{display:block;height:20px;background:red}\
            @container scroll-state(stuck: top){b{background:lime}}\
            @container r scroll-state(scrolled: top){b{background:blue}}</style>\
            <p style='height:50px'></p><div id=s><b></b></div><section></section>";
        let base = Url::parse("about:blank").unwrap();
        let prefs = MediaPrefs { height: Some(100.0), ..Default::default() };
        let mut page = Page::load(html, &base, 100.0, &LocalLoader, prefs);
        let (mut shown, _) = page.render(100.0, 0.0);
        let at = |p: &Pixmap, y: u32| {
            let p = p.pixel(5, y).unwrap().demultiply();
            (p.red(), p.green(), p.blue())
        };
        assert_eq!(at(&shown, 55), (255, 0, 0));
        for (y, row, want) in [(80.0, 85, (0, 255, 0)), (60.0, 65, (0, 0, 255)), (100.0, 105, (0, 255, 0))] {
            page.set_view((100.0, 100.0), y, Some(370.0));
            page.scroll_to(y);
            page.render_changed_into(100.0, 0.0, Some(0..370), &mut shown).expect("it changed");
            assert_eq!(at(&shown, row), want, "at {y}");
            assert_eq!(page.render(100.0, 0.0).0.data(), shown.data());
        }
    }

    /// E108-M6: a sticky box scrolls as far as where it was reaches, an inline
    /// one sticks within its block, not its line's anonymous box, and an auto
    /// margin does not hold one back.
    #[test]
    fn sticky_boxes_in_scrollers() {
        let html = "<style>*{margin:0}div{overflow:auto;height:100px;width:100px}</style>\
            <div id=f style='display:flex;flex-direction:column'><p style='height:80px;flex:none'></p>\
            <p style='position:sticky;bottom:0;flex:0 0 100px'></p></div>\
            <div id=o><a style='position:sticky;top:0;color:lime;font-size:40px'>x</a><p style='height:300px'></p></div>\
            <div><section style='display:flex;flex-direction:column;height:500px'>\
            <p style='margin-top:auto;position:sticky;bottom:0;height:100px;background:lime'></p></section></div>";
        let base = Url::parse("about:blank").unwrap();
        let mut page = Page::load(html, &base, 100.0, &LocalLoader, MediaPrefs::default());
        page.render(100.0, 0.0);
        let [f, o] = ["f", "o"].map(|n| svg_filter::find_by_id(page.document(), n).unwrap());
        assert!(page.scroll_by(f, 0.0, 1000.0));
        assert_eq!(page.document().scroll_offset(f), (0.0, 80.0));
        assert!(page.scroll_by(o, 0.0, 100.0));
        let shown = page.render(100.0, 0.0).0;
        let lime = (100..140).flat_map(|y| (0..30).map(move |x| (x, y))).filter(|&(x, y)| {
            let p = shown.pixel(x, y).unwrap().demultiply();
            (p.red(), p.green()) == (0, 255)
        });
        assert!(lime.count() > 20, "the text sticks, too");
        let auto = shown.pixel(50, 250).unwrap().demultiply();
        assert_eq!((auto.red(), auto.green()), (0, 255), "an auto margin keeps it in its block");
    }

    /// E108-M6: the window stays where the page's scripts scrolled it, and a
    /// fixed box in it, unless the root has what would hold it.
    #[test]
    #[cfg(feature = "js")]
    fn scripts_scroll_the_window_of_a_page() {
        let html = "<style>html{filter:blur(0)}body{margin:0}#f{position:fixed;top:0;height:10px;width:10px;\
            background:lime}</style><div id=f></div><div style='height:2000px'></div><script>scrollTo(0,300)</script>";
        let base = Url::parse("about:blank").unwrap();
        let page = Page::load(html, &base, 100.0, &LocalLoader, MediaPrefs::default());
        assert_eq!(page.scroll(), 300.0);
        let p = page.render(100.0, 0.0).0.pixel(5, 305).unwrap().demultiply();
        assert_eq!((p.red(), p.green()), (0, 255));
    }

    /// E108-M8: `overflow` cuts off and scrolls each way on its own.
    #[test]
    fn overflow_goes_by_the_axis() {
        let html = "<style>*{margin:0}div{width:20px;height:20px}p{width:60px;height:60px;background:red}</style>\
            <div id=a style='overflow:clip visible'><p></p></div><div style='height:60px'></div>\
            <div id=b style='overflow-x:auto;overflow-y:hidden'><p></p></div><div></div>";
        let base = Url::parse("about:blank").unwrap();
        let mut page = Page::load(html, &base, 100.0, &LocalLoader, MediaPrefs::default());
        let (shown, _) = page.render(100.0, 0.0);
        let red = |p: &Pixmap, x, y| p.pixel(x, y).unwrap().green() == 0;
        assert_eq!([(19, 59), (20, 5), (5, 99), (5, 101)].map(|(x, y)| red(&shown, x, y)), [true, false, true, false]);
        let b = svg_filter::find_by_id(page.document(), "b").unwrap();
        assert!(!page.scroll_by(b, 0.0, 10.0), "the wheel does not move what is hidden");
        assert!(page.scroll_by(b, 50.0, 0.0));
        assert_eq!(page.document().scroll_offset(b), (40.0, 0.0));
    }

    /// E108-M8: `background-attachment: fixed` is in the window.
    #[test]
    fn fixed_backgrounds_stay_in_the_window() {
        let html = "<style>body{margin:0}div{height:300px;\
            background:linear-gradient(red,red) fixed 0 10px/100% 10px no-repeat}</style><div></div>";
        let base = Url::parse("about:blank").unwrap();
        let prefs = MediaPrefs { height: Some(100.0), ..Default::default() };
        let mut page = Page::load(html, &base, 50.0, &LocalLoader, prefs);
        let rows = |p: &Pixmap| (0..300).filter(|y| p.pixel(5, *y).unwrap().green() == 0).collect::<Vec<u32>>();
        assert_eq!(rows(&page.render(50.0, 0.0).0), (10..20).collect::<Vec<_>>());
        assert!(page.scroll_to(40.0));
        assert_eq!(rows(&page.render(50.0, 0.0).0), (50..60).collect::<Vec<_>>());
    }

    /// E108-M4: `ch` and `ex` are those of the element's own font.
    #[test]
    fn ch_and_ex_are_of_the_font() {
        let html = "<style>p{width:10ch;height:10ex}#m{font-family:monospace}#b{font-weight:bold}\
            #c{width:calc(5ch + 5ch)}p{font-family:DejaVu Sans}</style><p id=a><p id=m><p id=b><p id=c><div style='font-size:2ch'>x</div>";
        let base = Url::parse("about:blank").unwrap();
        let page = Page::load(html, &base, 800.0, &LocalLoader, Default::default());
        let styled = page.styles(800.0, 0.0).0;
        let size = |id: &str| {
            let s = styled.get(svg_filter::find_by_id(page.document(), id).unwrap()).unwrap();
            let px = |l: &starfish_style::Length| match l {
                starfish_style::Length::Px(v) => *v,
                _ => panic!("{l:?}"),
            };
            (px(&s.width), px(&s.height))
        };
        let (a, m, b) = (size("a"), size("m"), size("b"));
        assert_eq!(size("c").0, a.0);
        for (id, (w, h)) in [("a", a), ("m", m), ("b", b)] {
            let s = styled.get(svg_filter::find_by_id(page.document(), id).unwrap()).unwrap();
            let q = caret_font(s);
            assert!((w - 10.0 * page.fonts.advance_width("0", &q)).abs() < 0.01, "{id}");
            assert!((h - 10.0 * page.fonts.line_metrics(&q).x_height).abs() < 0.01, "{id}");
        }
        assert!(b.0 > a.0, "bold digits are wider");
    }

    // --- E6-M2: @font-face end-to-end (vendored-only, deterministic) ---

    /// One vendored TTF served as the @font-face file: Liberation Serif, whose
    /// metrics differ from those of `sans-serif`, so a face change is visible.
    const WEBFONT_TTF: &[u8] = include_bytes!("../assets/LiberationSerif-Regular.ttf");
    const WEBFONT_BOLD_TTF: &[u8] = include_bytes!("../assets/LiberationSerif-Bold.ttf");

    /// The content width of the first TextRun matching `t`, laid out over the
    /// full E6-M2 pipeline (collect sheets → vendored FontDb → layout with the fonts
    /// it asks for) so @font-face faces drive measurement.
    fn webfont_run_width(html: &str, base: &Url, loader: &dyn ResourceLoader, t: &str) -> f32 {
        use starfish_layout::BoxKind;
        let doc = starfish_html::parse(html);
        let author = collect_author_sheets(&doc, base, loader);
        let styled = starfish_style::style_tree(&doc, &author);
        let fonts = FontDb::vendored_only();
        set_font_faces(&fonts, &author, base);
        let images = ImageStore::new(base.clone(), loader);
        let mut root = layout(&doc, &styled, 800.0, &FontMeasurer(&fonts), &images);
        while load_fonts(&fonts, &doc, base, loader) {
            root = layout(&doc, &styled, 800.0, &FontMeasurer(&fonts), &images);
        }
        fn find(b: &LayoutBox, t: &str) -> Option<f32> {
            if b.kind() == BoxKind::TextRun && b.text() == Some(t) {
                return Some(b.dimensions().content.width);
            }
            for c in b.children() {
                if let Some(w) = find(c, t) {
                    return Some(w);
                }
            }
            None
        }
        find(&root, t).unwrap_or_else(|| panic!("no text run {t:?}"))
    }

    /// Render the full E6-M2 pipeline (with @font-face loading) to a pixmap.
    fn render_webfont(html: &str, base: &Url, loader: &dyn ResourceLoader) -> Pixmap {
        let doc = starfish_html::parse(html);
        let author = collect_author_sheets(&doc, base, loader);
        let styled = starfish_style::style_tree(&doc, &author);
        let fonts = FontDb::vendored_only();
        set_font_faces(&fonts, &author, base);
        let images = ImageStore::new(base.clone(), loader);
        let mut root = layout(&doc, &styled, 440.0, &FontMeasurer(&fonts), &images);
        while load_fonts(&fonts, &doc, base, loader) {
            root = layout(&doc, &styled, 440.0, &FontMeasurer(&fonts), &images);
        }
        let h = clamp_dimension(root.dimensions().margin_box().height);
        paint(&root, &styled, &fonts, &images, &doc, 440, h)
    }

    /// Base64 of the vendored webfont, for a `data:` URL @font-face src.
    fn webfont_base64(bytes: &[u8]) -> String {
        use base64::engine::general_purpose::STANDARD;
        use base64::Engine as _;
        STANDARD.encode(bytes)
    }

    #[cfg(feature = "web-fonts")] // E104-M5
    #[test]
    fn font_face_file_url_drives_layout() {
        // @font-face served as a file:// ttf; the <p> using it measures with the
        // loaded face → width differs from the same <p> in the default sans.
        let dir = e3_dir();
        std::fs::write(dir.join("myfont.ttf"), WEBFONT_TTF).unwrap();
        let base = base_in(&dir);
        let with_face = "<html><head><style>\
            @font-face{font-family:\"MyFont\";src:url(\"myfont.ttf\")} \
            body{margin:0} p{margin:0;font-family:MyFont;font-size:20px}\
            </style></head><body><p>Reading</p></body></html>";
        let plain = "<html><head><style>\
            body{margin:0} p{margin:0;font-family:sans-serif;font-size:20px}\
            </style></head><body><p>Reading</p></body></html>";
        let a = webfont_run_width(with_face, &base, &LocalLoader, "Reading");
        let b = webfont_run_width(plain, &base, &LocalLoader, "Reading");
        assert!(a > 0.0 && b > 0.0);
        assert_ne!(
            a, b,
            "loaded @font-face face drove layout (a={a} vs sans b={b})"
        );
        // Glyph pixels are drawn.
        let pm = render_webfont(with_face, &base, &LocalLoader);
        assert!(
            any_pixel(&pm, |r, g, b| (r, g, b) != (255, 255, 255)),
            "glyph pixels present"
        );
    }

    #[cfg(feature = "web-fonts")] // E104-M5
    #[test]
    fn font_face_data_url_loads() {
        // @font-face via a base64 data: URL ttf, rendered through RouterLoader.
        let b64 = webfont_base64(WEBFONT_TTF);
        let with_face = format!(
            "<html><head><style>\
             @font-face{{font-family:\"MyFont\";src:url(\"data:font/ttf;base64,{b64}\")}} \
             body{{margin:0}} p{{margin:0;font-family:MyFont;font-size:20px}}\
             </style></head><body><p>Reading</p></body></html>"
        );
        let plain = "<html><head><style>\
            body{margin:0} p{margin:0;font-family:sans-serif;font-size:20px}\
            </style></head><body><p>Reading</p></body></html>";
        let base = data_base();
        let a = webfont_run_width(&with_face, &base, &RouterLoader::new(), "Reading");
        let b = webfont_run_width(plain, &base, &RouterLoader::new(), "Reading");
        assert_ne!(a, b, "data: @font-face loaded and drove layout");
    }

    #[test]
    fn font_face_weight_selects_bold() {
        // Two @font-face rules for one family (weight 400 + 700, distinct
        // metrics). A weight:700 paragraph measures with the bold face.
        let dir = e3_dir();
        std::fs::write(dir.join("reg.ttf"), WEBFONT_TTF).unwrap();
        std::fs::write(dir.join("bold.ttf"), WEBFONT_BOLD_TTF).unwrap();
        let base = base_in(&dir);
        let style = "@font-face{font-family:\"MyFont\";src:url(\"reg.ttf\");font-weight:400} \
            @font-face{font-family:\"MyFont\";src:url(\"bold.ttf\");font-weight:700} \
            body{margin:0} p{margin:0;font-family:MyFont;font-size:20px}";
        let reg_html = format!(
            "<html><head><style>{style}</style></head>\
            <body><p style='font-weight:400'>Reading</p></body></html>"
        );
        let bold_html = format!(
            "<html><head><style>{style}</style></head>\
            <body><p style='font-weight:700'>Reading</p></body></html>"
        );
        let reg = webfont_run_width(&reg_html, &base, &LocalLoader, "Reading");
        let bold = webfont_run_width(&bold_html, &base, &LocalLoader, "Reading");
        assert_ne!(
            reg, bold,
            "weight 700 picks the distinct bold @font-face (reg={reg} bold={bold})"
        );
    }

    #[test]
    fn font_face_failed_src_falls_back_no_panic() {
        // A missing src file → the rule registers nothing; the family falls back
        // to the next family (sans-serif). No panic; glyph pixels still drawn.
        let dir = e3_dir();
        let base = base_in(&dir);
        let html = "<html><head><style>\
            @font-face{font-family:\"MyFont\";src:url(\"nope.ttf\")} \
            body{margin:0} p{margin:0;font-family:MyFont,sans-serif;font-size:20px}\
            </style></head><body><p>Reading</p></body></html>";
        let with = webfont_run_width(html, &base, &LocalLoader, "Reading");
        let sans = "<html><head><style>\
            body{margin:0} p{margin:0;font-family:sans-serif;font-size:20px}\
            </style></head><body><p>Reading</p></body></html>";
        let fallback = webfont_run_width(sans, &base, &LocalLoader, "Reading");
        assert_eq!(with, fallback, "failed @font-face → sans-serif fallback");
        let pm = render_webfont(html, &base, &LocalLoader);
        assert!(
            any_pixel(&pm, |r, g, b| (r, g, b) != (255, 255, 255)),
            "glyph pixels present"
        );
    }

    #[test]
    fn font_face_unsupported_format_skipped() {
        // A src of a format we do not read is skipped → family falls back; no panic.
        let dir = e3_dir();
        std::fs::write(dir.join("x.svg"), WEBFONT_TTF).unwrap(); // bytes irrelevant
        let base = base_in(&dir);
        let html = "<html><head><style>\
            @font-face{font-family:\"MyFont\";src:url(\"x.svg\") format(\"svg\")} \
            body{margin:0} p{margin:0;font-family:MyFont,sans-serif;font-size:20px}\
            </style></head><body><p>Reading</p></body></html>";
        let with = webfont_run_width(html, &base, &LocalLoader, "Reading");
        let sans = "<html><head><style>\
            body{margin:0} p{margin:0;font-family:sans-serif;font-size:20px}\
            </style></head><body><p>Reading</p></body></html>";
        let fallback = webfont_run_width(sans, &base, &LocalLoader, "Reading");
        assert_eq!(with, fallback, "svg src skipped → sans-serif fallback");
    }

    #[test]
    fn unused_font_face_does_not_change_other_text() {
        // NO-REGRESSION: an @font-face whose family no element uses must not
        // perturb the rest of the page — a default-font paragraph renders
        // byte-identically with and without the (loaded but unused) face.
        let dir = e3_dir();
        std::fs::write(dir.join("myfont.ttf"), WEBFONT_TTF).unwrap();
        let base = base_in(&dir);
        let plain = "<html><head><style>\
            body{margin:0;color:#000000} p{margin:0;font-size:20px}\
            </style></head><body><p>Hello world</p></body></html>";
        let with_unused = "<html><head><style>\
            @font-face{font-family:\"Unused\";src:url(\"myfont.ttf\")} \
            body{margin:0;color:#000000} p{margin:0;font-size:20px}\
            </style></head><body><p>Hello world</p></body></html>";
        let a = render_webfont(plain, &base, &LocalLoader);
        let b = render_webfont(with_unused, &base, &LocalLoader);
        assert_eq!(
            a.data(),
            b.data(),
            "unused @font-face must not change page pixels"
        );
    }

    // --- E9-M1: inline SVG end-to-end pixel rendering ---

    #[test]
    fn svg_rect_fills_red_interior_white_outside() {
        // svg at (0,0) 100x100 (body margin 0); red rect at (10,10,80,80).
        let pm = render_html_cwd(
            "<html><body style='margin:0'>\
             <svg width='100' height='100'>\
             <rect x='10' y='10' width='80' height='80' fill='red'/></svg></body></html>",
            320.0,
        );
        let (r, g, b, _) = px(&pm, 50, 50);
        assert!(
            r > 200 && g < 60 && b < 60,
            "interior red, got {:?}",
            (r, g, b)
        );
        // outside the rect (but inside the svg box) is white background.
        let (r2, g2, b2, _) = px(&pm, 2, 2);
        assert!(
            r2 > 240 && g2 > 240 && b2 > 240,
            "outside white, got {:?}",
            (r2, g2, b2)
        );
    }

    #[test]
    fn svg_circle_fills_blue_center() {
        let pm = render_html_cwd(
            "<html><body style='margin:0'>\
             <svg width='100' height='100'>\
             <circle cx='50' cy='50' r='40' fill='blue'/></svg></body></html>",
            320.0,
        );
        let (r, g, b, _) = px(&pm, 50, 50);
        assert!(
            b > 200 && r < 60 && g < 60,
            "center blue, got {:?}",
            (r, g, b)
        );
        // a corner is outside the circle → white.
        let (r2, g2, b2, _) = px(&pm, 3, 3);
        assert!(
            r2 > 240 && g2 > 240 && b2 > 240,
            "corner white, got {:?}",
            (r2, g2, b2)
        );
    }

    #[test]
    fn svg_viewbox_scales_rect_to_canvas() {
        // viewBox 0 0 10 10 on a 100x100 box: user (1,1,8,8) → canvas (10..90).
        let pm = render_html_cwd(
            "<html><body style='margin:0'>\
             <svg width='100' height='100' viewBox='0 0 10 10'>\
             <rect x='1' y='1' width='8' height='8' fill='red'/></svg></body></html>",
            320.0,
        );
        let (r, _, b, _) = px(&pm, 50, 50);
        assert!(
            r > 200 && b < 60,
            "scaled rect center red, got {:?}",
            (r, b)
        );
        let (r2, g2, b2, _) = px(&pm, 5, 5);
        assert!(
            r2 > 240 && g2 > 240 && b2 > 240,
            "scaled rect corner white, got {:?}",
            (r2, g2, b2)
        );
    }

    #[test]
    fn svg_visual_rect_circle_ellipse_line() {
        // The milestone artifact: red rect, green circle, blue ellipse, stroked
        // line — confirm each color shows somewhere in the canvas.
        let pm = render_html_cwd(
            "<html><body style='margin:0'>\
             <svg width='240' height='120' viewBox='0 0 240 120'>\
             <rect x='10' y='10' width='60' height='60' fill='red'/>\
             <circle cx='120' cy='40' r='30' fill='green'/>\
             <ellipse cx='200' cy='40' rx='30' ry='15' fill='blue'/>\
             <line x1='10' y1='100' x2='230' y2='100' stroke='black' stroke-width='4'/>\
             </svg></body></html>",
            320.0,
        );
        // red rect interior.
        let (r, g, b, _) = px(&pm, 40, 40);
        assert!(r > 200 && g < 60 && b < 60, "red rect, got {:?}", (r, g, b));
        // green circle center.
        let (r2, g2, b2, _) = px(&pm, 120, 40);
        assert!(
            g2 > 100 && r2 < 60 && b2 < 60,
            "green circle, got {:?}",
            (r2, g2, b2)
        );
        // blue ellipse center.
        let (r3, g3, b3, _) = px(&pm, 200, 40);
        assert!(
            b3 > 200 && r3 < 60 && g3 < 60,
            "blue ellipse, got {:?}",
            (r3, g3, b3)
        );
        // stroked line: a dark pixel along y≈100.
        let (r4, g4, b4, _) = px(&pm, 120, 100);
        assert!(
            r4 < 80 && g4 < 80 && b4 < 80,
            "line dark, got {:?}",
            (r4, g4, b4)
        );
    }

    #[test]
    fn no_svg_page_renders_byte_identical() {
        // A page with no <svg> must render byte-for-byte identically (the doc
        // threading + new BoxKind must not perturb existing output).
        let html = "<html><body><div style='background:#0000ff;width:40px;height:30px'></div>\
                    <p>hello world</p></body></html>";
        let a = render_html_cwd(html, 300.0);
        let b = render_html_cwd(html, 300.0);
        assert_eq!(a.data(), b.data(), "non-svg render must be deterministic");
        // sanity: the blue div paints.
        let (rr, gg, bb, _) = px(&a, 10, 10);
        assert!(
            bb > 200 && rr < 60 && gg < 60,
            "blue div present, got {:?}",
            (rr, gg, bb)
        );
    }

    // --- E9-M2: <path> / <polygon> / <polyline> end-to-end pixels ---

    /// A 5-point self-intersecting star `d` (pentagram, {5/2}) centered in a
    /// 100×100 box (R=45 about (50,50)): the 5 outer points are connected by
    /// skipping one each step (144° apart), so the edges cross and the inner
    /// pentagon is wound twice (filled by nonzero, a hole under evenodd).
    const STAR_D: &str = "M50.0 5.0 L76.5 86.4 L7.2 36.1 L92.8 36.1 L23.5 86.4 Z";

    #[test]
    fn svg_path_triangle_fills() {
        let pm = render_html_cwd(
            "<html><body style='margin:0'>\
             <svg width='100' height='100'>\
             <path d='M10 10 L90 10 L50 90 Z' fill='red'/></svg></body></html>",
            320.0,
        );
        // centroid (~50,37) inside the triangle → red.
        let (r, g, b, _) = px(&pm, 50, 37);
        assert!(
            r > 200 && g < 60 && b < 60,
            "triangle interior red, got {:?}",
            (r, g, b)
        );
        // a top corner outside the triangle → white.
        let (r2, g2, b2, _) = px(&pm, 5, 5);
        assert!(
            r2 > 240 && g2 > 240 && b2 > 240,
            "corner white, got {:?}",
            (r2, g2, b2)
        );
    }

    #[test]
    fn svg_path_fill_rule_evenodd_makes_center_hole() {
        // evenodd: the star center is the hole (background); nonzero: filled.
        let eo = render_html_cwd(
            &format!(
                "<html><body style='margin:0'><svg width='100' height='100'>\
                 <path d='{STAR_D}' fill='red' fill-rule='evenodd'/></svg></body></html>"
            ),
            320.0,
        );
        let (r, g, b, _) = px(&eo, 50, 50);
        assert!(
            r > 240 && g > 240 && b > 240,
            "evenodd center is a hole, got {:?}",
            (r, g, b)
        );

        let nz = render_html_cwd(
            &format!(
                "<html><body style='margin:0'><svg width='100' height='100'>\
                 <path d='{STAR_D}' fill='red' fill-rule='nonzero'/></svg></body></html>"
            ),
            320.0,
        );
        let (r2, g2, b2, _) = px(&nz, 50, 50);
        assert!(
            r2 > 200 && g2 < 60 && b2 < 60,
            "nonzero center filled red, got {:?}",
            (r2, g2, b2)
        );
    }

    #[test]
    fn svg_polyline_strokes_legs() {
        let pm = render_html_cwd(
            "<html><body style='margin:0'>\
             <svg width='100' height='100'>\
             <polyline points='10,10 50,50 90,10' fill='none' stroke='black' \
             stroke-width='4'/></svg></body></html>",
            320.0,
        );
        // a point on the left leg (midpoint ~30,30) is dark.
        let (r, g, b, _) = px(&pm, 30, 30);
        assert!(
            r < 80 && g < 80 && b < 80,
            "left leg dark, got {:?}",
            (r, g, b)
        );
        // below the V, between the legs → white.
        let (r2, g2, b2, _) = px(&pm, 50, 80);
        assert!(
            r2 > 240 && g2 > 240 && b2 > 240,
            "below V white, got {:?}",
            (r2, g2, b2)
        );
    }

    #[test]
    fn svg_polyline_round_cap_extends_past_endpoint() {
        // A single horizontal segment from (20,50) to (80,50), stroke-width 10.
        // Round caps add a half-disc past x=80; butt caps do not.
        let round = render_html_cwd(
            "<html><body style='margin:0'><svg width='100' height='100'>\
             <polyline points='20,50 80,50' fill='none' stroke='black' \
             stroke-width='10' stroke-linecap='round'/></svg></body></html>",
            320.0,
        );
        let butt = render_html_cwd(
            "<html><body style='margin:0'><svg width='100' height='100'>\
             <polyline points='20,50 80,50' fill='none' stroke='black' \
             stroke-width='10' stroke-linecap='butt'/></svg></body></html>",
            320.0,
        );
        // just past the endpoint (x=83, y=50): dark for round, white for butt.
        let (rr, rg, rb, _) = px(&round, 83, 50);
        assert!(
            rr < 80 && rg < 80 && rb < 80,
            "round cap dark past end, got {:?}",
            (rr, rg, rb)
        );
        let (br, bg, bb, _) = px(&butt, 83, 50);
        assert!(
            br > 240 && bg > 240 && bb > 240,
            "butt cap white past end, got {:?}",
            (br, bg, bb)
        );
    }

    #[test]
    fn svg_path_arc_renders_curved() {
        // Quarter-circle arc from (90,50) to (50,90), radius 40 about (50,50).
        // Midpoint of the arc ≈ (50,50)+40·(cos45,sin45) ≈ (78.3, 78.3).
        let pm = render_html_cwd(
            "<html><body style='margin:0'><svg width='100' height='100'>\
             <path d='M90 50 A40 40 0 0 1 50 90' fill='none' stroke='black' \
             stroke-width='4'/></svg></body></html>",
            320.0,
        );
        // a point on the arc is dark.
        let (r, g, b, _) = px(&pm, 78, 78);
        assert!(
            r < 90 && g < 90 && b < 90,
            "arc pixel dark, got {:?}",
            (r, g, b)
        );
        // the chord midpoint (~70,70), well inside the arc, is white (not a line).
        let (r2, g2, b2, _) = px(&pm, 60, 60);
        assert!(
            r2 > 240 && g2 > 240 && b2 > 240,
            "inside-arc white, got {:?}",
            (r2, g2, b2)
        );
    }

    #[test]
    fn svg_visual_star_polyline_arc() {
        // The milestone artifact: a gold filled star, a blue stroked zigzag
        // polyline, and a black stroked arc — confirm each renders.
        let pm = render_html_cwd(
            "<html><body style='margin:0'><svg width='300' height='120' viewBox='0 0 300 120'>\
                 <path d='M50.0 7.0 L78.2 93.8 L4.3 40.2 L95.7 40.2 L21.8 93.8 Z' \
                   fill='#ffd700'/>\
                 <polyline points='110,20 140,100 170,20 200,100 230,20' fill='none' \
                   stroke='blue' stroke-width='4'/>\
                 <path d='M250 90 A40 40 0 0 1 290 50' fill='none' stroke='black' \
                   stroke-width='4'/>\
                 </svg></body></html>",
            320.0,
        );
        // star body (gold ≈ (255,215,0)) somewhere near a tip.
        let mut gold = false;
        for y in 10..100 {
            for x in 0..100 {
                let (r, g, b, _) = px(&pm, x, y);
                if r > 200 && g > 150 && b < 90 {
                    gold = true;
                    break;
                }
            }
        }
        assert!(gold, "gold star pixels present");
        // blue zigzag somewhere in the middle band.
        let mut blue = false;
        for y in 20..100 {
            for x in 110..230 {
                let (r, g, b, _) = px(&pm, x, y);
                if b > 180 && r < 90 && g < 90 {
                    blue = true;
                    break;
                }
            }
        }
        assert!(blue, "blue polyline pixels present");
        // black arc somewhere in the right band.
        let mut dark = false;
        for y in 50..100 {
            for x in 250..300 {
                let (r, g, b, _) = px(&pm, x, y);
                if r < 80 && g < 80 && b < 80 {
                    dark = true;
                    break;
                }
            }
        }
        assert!(dark, "dark arc pixels present");
    }

    // --- E9-M3: transform / <g> / gradients / <text> end-to-end pixels ---

    #[test]
    fn svg_translate_shifts_rect_pixels() {
        // a rect translated +50 in x paints its red where x≈55..85 and leaves
        // the un-translated origin (x≈5) white.
        let pm = render_html_cwd(
            "<html><body style='margin:0'>\
             <svg width='100' height='100'>\
             <rect x='0' y='40' width='30' height='20' fill='red' transform='translate(50,0)'/>\
             </svg></body></html>",
            320.0,
        );
        let (r, g, b, _) = px(&pm, 65, 50);
        assert!(
            r > 200 && g < 60 && b < 60,
            "translated rect at x=65 red, got {:?}",
            (r, g, b)
        );
        // the original (un-translated) position is white.
        let (r2, g2, b2, _) = px(&pm, 10, 50);
        assert!(
            r2 > 240 && g2 > 240 && b2 > 240,
            "origin white, got {:?}",
            (r2, g2, b2)
        );
    }

    #[test]
    fn svg_g_translate_shifts_child_pixels() {
        let pm = render_html_cwd(
            "<html><body style='margin:0'>\
             <svg width='100' height='100'>\
             <g transform='translate(40,40)'>\
             <rect x='0' y='0' width='20' height='20' fill='blue'/></g></svg></body></html>",
            320.0,
        );
        // child painted at (40..60, 40..60).
        let (r, g, b, _) = px(&pm, 50, 50);
        assert!(
            b > 200 && r < 60 && g < 60,
            "g-translated rect blue, got {:?}",
            (r, g, b)
        );
        // the rect's user origin (0,0) is white.
        let (r2, g2, b2, _) = px(&pm, 5, 5);
        assert!(
            r2 > 240 && g2 > 240 && b2 > 240,
            "origin white, got {:?}",
            (r2, g2, b2)
        );
    }

    #[test]
    fn svg_linear_gradient_left_red_right_blue() {
        // objectBoundingBox red→blue gradient over a rect: left edge red-dominant,
        // right edge blue-dominant.
        let pm = render_html_cwd(
            "<html><body style='margin:0'>\
             <svg width='100' height='100'>\
             <defs><linearGradient id='g'>\
             <stop offset='0' stop-color='red'/><stop offset='1' stop-color='blue'/>\
             </linearGradient></defs>\
             <rect x='10' y='10' width='80' height='80' fill='url(#g)'/></svg></body></html>",
            320.0,
        );
        let (lr, _, lb, _) = px(&pm, 15, 50);
        let (rr, _, rb, _) = px(&pm, 85, 50);
        assert!(lr > lb, "left red-dominant, got r={lr} b={lb}");
        assert!(rb > rr, "right blue-dominant, got r={rr} b={rb}");
        // and the gradient actually varies: left is redder than right.
        assert!(
            lr > rr && rb > lb,
            "gradient varies l->r: l=({lr},{lb}) r=({rr},{rb})"
        );
    }

    #[test]
    fn svg_radial_gradient_center_red_corner_blue() {
        let pm = render_html_cwd(
            "<html><body style='margin:0'>\
             <svg width='100' height='100'>\
             <defs><radialGradient id='r' cx='0.5' cy='0.5' r='0.5'>\
             <stop offset='0' stop-color='red'/><stop offset='1' stop-color='blue'/>\
             </radialGradient></defs>\
             <rect x='0' y='0' width='100' height='100' fill='url(#r)'/></svg></body></html>",
            320.0,
        );
        let (cr, _, cb, _) = px(&pm, 50, 50);
        let (er, _, eb, _) = px(&pm, 6, 6);
        assert!(cr > cb, "center red-dominant, got r={cr} b={cb}");
        assert!(eb > er, "corner blue-dominant, got r={er} b={eb}");
    }

    #[test]
    fn svg_text_renders_above_baseline() {
        // text baseline at y=40; colored glyph pixels should appear in the band
        // above the baseline, and white well below it.
        let pm = render_html_cwd(
            "<html><body style='margin:0'>\
             <svg width='200' height='100'>\
             <text x='10' y='40' fill='red' font-size='28'>HI</text></svg></body></html>",
            320.0,
        );
        // some red pixel in the glyph band (x 10..60, y 18..40).
        let mut red_glyph = false;
        for y in 18..40 {
            for x in 10..60 {
                let (r, g, b, _) = px(&pm, x, y);
                if r > 150 && g < 100 && b < 100 {
                    red_glyph = true;
                    break;
                }
            }
        }
        assert!(red_glyph, "red glyph pixels above baseline");
        // well below the baseline is white.
        let (r2, g2, b2, _) = px(&pm, 20, 80);
        assert!(
            r2 > 240 && g2 > 240 && b2 > 240,
            "below baseline white, got {:?}",
            (r2, g2, b2)
        );
    }

    #[test]
    fn svg_visual_m3_gradients_group_text() {
        // The E9-M3 done-when artifact: a linearGradient rect, a radialGradient
        // circle, a transformed group, and baseline-positioned text.
        let pm = render_html_cwd(
            "<html><body style='margin:0'>\
             <svg width='300' height='140' viewBox='0 0 300 140'>\
             <defs>\
             <linearGradient id='lg'><stop offset='0' stop-color='red'/>\
             <stop offset='1' stop-color='blue'/></linearGradient>\
             <radialGradient id='rg' cx='0.5' cy='0.5' r='0.5'>\
             <stop offset='0' stop-color='red'/><stop offset='1' stop-color='blue'/></radialGradient>\
             </defs>\
             <rect x='10' y='10' width='100' height='60' fill='url(#lg)'/>\
             <circle cx='170' cy='40' r='30' fill='url(#rg)'/>\
             <g transform='translate(0,80)'><rect x='10' y='0' width='40' height='40' fill='green'/></g>\
             <text x='150' y='120' fill='#222' font-size='22' text-anchor='middle'>SVG</text>\
             </svg></body></html>",
            320.0,
        );
        // linear gradient rect varies left(red)→right(blue).
        let (lr, _, lb, _) = px(&pm, 15, 40);
        let (rr2, _, rb2, _) = px(&pm, 105, 40);
        assert!(
            lr > lb && rb2 > rr2,
            "linear gradient l=({lr},{lb}) r=({rr2},{rb2})"
        );
        // radial circle center red-ish.
        let (cr, _, cb, _) = px(&pm, 170, 40);
        assert!(cr > cb, "radial center red-dominant, got r={cr} b={cb}");
        // green group rect.
        let (gr, gg, gb, _) = px(&pm, 30, 100);
        assert!(
            gg > 100 && gr < 100 && gb < 100,
            "green group rect, got {:?}",
            (gr, gg, gb)
        );
        // dark text somewhere in the text band.
        let mut dark = false;
        for y in 95..125 {
            for x in 110..200 {
                let (r, g, b, _) = px(&pm, x, y);
                if r < 90 && g < 90 && b < 90 {
                    dark = true;
                    break;
                }
            }
        }
        assert!(dark, "dark text pixels present");
    }

    // --- E17-M1: animation clock ---

    #[test]
    fn no_animation_page_byte_identical_at_zero() {
        // A page with no @keyframes must render identically through both entry
        // points (the animation pass is gated off → identical StyledTree → PNG).
        let html = "<html><head><style>\
            body{margin:0} div{width:100px;height:50px;background:#ff0000}\
            </style></head><body><div></div></body></html>";
        let dir = e3_dir();
        let plain = render_document(html, &base_in(&dir), 200.0, &LocalLoader);
        let at0 = render_document_at(html, &base_in(&dir), 200.0, &LocalLoader, 0.0);
        assert_eq!(
            plain.data(),
            at0.data(),
            "no-animation page must be identical"
        );
    }

    #[test]
    fn animation_background_color_samples_at_clock() {
        // background-color animates black→white over 10s; at t=5 the block is
        // mid-gray. The keyframes presence gates the pass on even at t arbitrary.
        let html = "<html><head><style>\
            body{margin:0} \
            div{width:100px;height:50px;background-color:#000000;animation:c 10s linear} \
            @keyframes c{from{background-color:#000000}to{background-color:#ffffff}}\
            </style></head><body><div></div></body></html>";
        let dir = e3_dir();
        let pm = render_document_at(html, &base_in(&dir), 200.0, &LocalLoader, 5.0);
        let (r, g, b, _) = px(&pm, 10, 10);
        assert!(
            (120..=136).contains(&r) && (120..=136).contains(&g) && (120..=136).contains(&b),
            "mid-gray block, got {r},{g},{b}"
        );
    }

    // --- E17-M3: transitions ---

    /// A box with `transition: background-color 10s linear`; a script switches the
    /// background black→white. At t=5 the sampled bg is mid-gray; t=0 → black;
    /// t=10 → white.
    fn transition_bg_html() -> &'static str {
        "<html><head><style>\
            body{margin:0} \
            #x{width:100px;height:50px;background-color:#000000;transition:background-color 10s linear}\
            </style></head><body><div id='x'></div>\
            <script>const x=document.getElementById('x');x.offsetWidth;\
            x.style.background='#ffffff'</script>\
            </body></html>"
    }

    #[cfg(feature = "js")] // E104-M5
    #[test]
    fn transition_background_color_samples_at_clock() {
        let dir = e3_dir();
        let pm = render_document_at(
            transition_bg_html(),
            &base_in(&dir),
            200.0,
            &LocalLoader,
            5.0,
        );
        let (r, g, b, _) = px(&pm, 10, 10);
        assert!(
            (120..=136).contains(&r) && (120..=136).contains(&g) && (120..=136).contains(&b),
            "mid-gray block, got {r},{g},{b}"
        );
    }

    #[cfg(feature = "js")] // E104-M5
    #[test]
    fn transition_endpoints_from_and_to() {
        let dir = e3_dir();
        // t=0 → from (black).
        let p0 = render_document_at(
            transition_bg_html(),
            &base_in(&dir),
            200.0,
            &LocalLoader,
            0.0,
        );
        assert_eq!(px(&p0, 10, 10), (0, 0, 0, 255));
        // t=10 → to (white).
        let p10 = render_document_at(
            transition_bg_html(),
            &base_in(&dir),
            200.0,
            &LocalLoader,
            10.0,
        );
        assert_eq!(px(&p10, 10, 10), (255, 255, 255, 255));
    }

    #[test]
    fn no_transition_page_byte_identical() {
        // A page with no transition declared renders identically through both
        // entry points (the transition pass is gated off).
        let html = "<html><head><style>\
            body{margin:0} div{width:100px;height:50px;background:#00ff00}\
            </style></head><body><div></div></body></html>";
        let dir = e3_dir();
        let plain = render_document(html, &base_in(&dir), 200.0, &LocalLoader);
        let at5 = render_document_at(html, &base_in(&dir), 200.0, &LocalLoader, 5.0);
        assert_eq!(
            plain.data(),
            at5.data(),
            "no-transition page must be identical"
        );
    }

    // --- E20-M1: <canvas> 2D op replay into the page ---

    #[cfg(feature = "js")] // E104-M5
    #[cfg(feature = "canvas")] // E104-M5
    #[test]
    fn canvas_fill_rect_paints_red() {
        // 100×80 canvas at the page origin (margin:0); backing == box (sx=sy=1).
        // fillRect red at (10,10,30,30) → inside red, undrawn area white (the
        // transparent backing composited over the white page).
        let html = "<html><head><style>body{margin:0}</style></head>\
            <body><canvas id='c' width='100' height='80'></canvas>\
            <script>\
              var ctx = document.getElementById('c').getContext('2d');\
              ctx.fillStyle = '#ff0000';\
              ctx.fillRect(10, 10, 30, 30);\
            </script></body></html>";
        let pm = render_html_cwd(html, 200.0);
        assert_eq!(
            px(&pm, 20, 20),
            (255, 0, 0, 255),
            "inside the fillRect is red"
        );
        assert_eq!(
            px(&pm, 60, 60),
            (255, 255, 255, 255),
            "undrawn canvas area shows the white page through"
        );
    }

    #[cfg(feature = "js")] // E104-M5
    #[cfg(feature = "canvas")] // E104-M5
    #[test]
    fn canvas_clear_rect_erases() {
        // Fill the whole canvas red, then clearRect a hole back to transparent.
        let html = "<html><head><style>body{margin:0}</style></head>\
            <body><canvas id='c' width='100' height='80'></canvas>\
            <script>\
              var ctx = document.getElementById('c').getContext('2d');\
              ctx.fillStyle = '#ff0000';\
              ctx.fillRect(0, 0, 100, 80);\
              ctx.clearRect(10, 10, 30, 30);\
            </script></body></html>";
        let pm = render_html_cwd(html, 200.0);
        assert_eq!(px(&pm, 5, 5), (255, 0, 0, 255), "filled area stays red");
        assert_eq!(
            px(&pm, 20, 20),
            (255, 255, 255, 255),
            "cleared area is transparent → white page"
        );
    }

    #[cfg(feature = "js")] // E104-M5
    #[cfg(feature = "canvas")] // E104-M5
    #[test]
    fn canvas_stroke_path_renders() {
        // A thick blue stroked horizontal line across the canvas.
        let html = "<html><head><style>body{margin:0}</style></head>\
            <body><canvas id='c' width='100' height='80'></canvas>\
            <script>\
              var ctx = document.getElementById('c').getContext('2d');\
              ctx.strokeStyle = '#0000ff';\
              ctx.lineWidth = 10;\
              ctx.beginPath();\
              ctx.moveTo(0, 40);\
              ctx.lineTo(100, 40);\
              ctx.stroke();\
            </script></body></html>";
        let pm = render_html_cwd(html, 200.0);
        let (r, g, b, a) = px(&pm, 50, 40);
        assert!(
            b > 200 && r < 60 && g < 60 && a > 200,
            "stroke is blue: {:?}",
            (r, g, b, a)
        );
    }

    #[test]
    fn page_without_canvas_byte_identical() {
        // BYTE-IDENTITY: a page with no <canvas> is unaffected by E20-M1.
        let html = "<html><head><style>\
            body{margin:0} div{width:100px;height:50px;background:#00ff00}\
            </style></head><body><div></div></body></html>";
        let pm = render_html_cwd(html, 200.0);
        assert_eq!(px(&pm, 10, 10), (0, 255, 0, 255), "green box unchanged");
    }

    #[test]
    fn ruby_annotation_renders_above_base() {
        // E56-M1: <ruby>X<rt>kan</rt></ruby> stacks the smaller "kan" annotation
        // above the base "X". The annotation occupies a top band of text pixels;
        // the base occupies a band strictly below it.
        let html = "<html><head><style>body{margin:0}</style></head>\
            <body><ruby>X<rt>kan</rt><rp>(</rp></ruby></body></html>";
        let pm = render_html_cwd(html, 200.0);
        // Collect the y of every dark (text) pixel near the top-left unit.
        let mut text_rows: Vec<u32> = Vec::new();
        for y in 0..pm.height().min(60) {
            for x in 0..pm.width().min(80) {
                let (r, g, b, _) = px(&pm, x, y);
                if r < 128 && g < 128 && b < 128 {
                    text_rows.push(y);
                    break;
                }
            }
        }
        assert!(text_rows.len() >= 2, "ruby renders text: {text_rows:?}");
        let top = *text_rows.first().unwrap();
        let bottom = *text_rows.last().unwrap();
        // The annotation row is above the base row (stacked, not on one line).
        assert!(
            bottom > top + 4,
            "annotation stacked above base (top={top} bottom={bottom})"
        );
    }

    #[test]
    fn initial_letter_drop_cap_is_taller() {
        // E56-M2: `p::first-letter{initial-letter:3}` paints the first letter as a
        // big drop cap. The dark-text column at the very left edge (the enlarged
        // "H") spans far more vertical rows than a normal 16px glyph would.
        let html = "<html><head><style>body{margin:0} \
            p{margin:0;font-size:16px} p::first-letter{initial-letter:3}</style></head>\
            <body><p>Hello world this is a paragraph of wrapping text</p></body></html>";
        let pm = render_html_cwd(html, 300.0);
        // Vertical extent of dark text pixels in the left strip (the drop cap).
        let mut min_y: Option<u32> = None;
        let mut max_y = 0u32;
        for y in 0..pm.height().min(120) {
            for x in 0..pm.width().min(20) {
                let (r, g, b, _) = px(&pm, x, y);
                if r < 128 && g < 128 && b < 128 {
                    min_y.get_or_insert(y);
                    max_y = y;
                    break;
                }
            }
        }
        let span = max_y - min_y.expect("drop cap renders dark pixels");
        // A plain 16px letter spans ~16 rows; the 3× drop cap spans well beyond
        // a single normal glyph (allow ample slack for AA/hinting).
        assert!(span > 24, "drop cap is enlarged (left-strip span={span})");
    }

    // --- E74-M1: stroke-dasharray pixels ---

    /// Is the pixel at (x, y) dark (stroke) rather than the white canvas?
    fn dark(pm: &Pixmap, x: u32, y: u32) -> bool {
        let p = pm.pixel(x, y).unwrap();
        p.red() < 64 && p.green() < 64 && p.blue() < 64
    }

    fn dashed_line(extra: &str) -> Pixmap {
        let html = format!(
            "<html><head><style>body{{margin:0}}</style></head><body>\
             <svg width='100' height='20'><line x1='0' y1='10' x2='100' y2='10' \
             stroke='black' stroke-width='4' {extra}/></svg></body></html>"
        );
        render_html_cwd(&html, 200.0)
    }

    #[test]
    fn svg_dasharray_paints_dashes_and_gaps() {
        let pm = dashed_line("stroke-dasharray='10 10'");
        // Dashes on [0,10), [20,30), …; gaps on [10,20), [30,40), …
        for x in [2, 5, 8, 22, 25, 45, 85] {
            assert!(dark(&pm, x, 10), "x={x} should be in a dash");
        }
        for x in [12, 15, 18, 35, 55, 95] {
            assert!(!dark(&pm, x, 10), "x={x} should be in a gap");
        }
    }

    #[test]
    fn svg_dashoffset_shifts_pattern() {
        // Offset 10 starts the pattern inside its gap → gap first, then dash.
        let pm = dashed_line("stroke-dasharray='10 10' stroke-dashoffset='10'");
        assert!(!dark(&pm, 5, 10), "x=5 is now a gap");
        assert!(dark(&pm, 15, 10), "x=15 is now a dash");
    }

    #[test]
    fn svg_invalid_dasharray_renders_solid() {
        let solid = dashed_line("");
        for extra in [
            "stroke-dasharray='none'",
            "stroke-dasharray='0 0'",
            "stroke-dasharray='4 -1'",
        ] {
            let pm = dashed_line(extra);
            assert_eq!(
                pm.data(),
                solid.data(),
                "{extra} must render like a solid stroke"
            );
        }
    }

    // --- E74-M2: stroke-miterlimit pixels ---

    fn sharp_join(extra: &str) -> Pixmap {
        // A 64° apex at (50,20): the miter ratio is 1/sin(32°) ≈ 1.89, so the
        // miter tip of a 10-wide stroke reaches y ≈ 20 − 9.4 ≈ 10.6.
        let html = format!(
            "<html><head><style>body{{margin:0}}</style></head><body>\
             <svg width='100' height='100'><polyline points='0,100 50,20 100,100' \
             fill='none' stroke='black' stroke-width='10' {extra}/></svg></body></html>"
        );
        render_html_cwd(&html, 200.0)
    }

    #[test]
    fn svg_miterlimit_bevels_sharp_join() {
        let miter = sharp_join("");
        assert!(dark(&miter, 50, 13), "default limit 4 keeps the miter spike");
        let bevel = sharp_join("stroke-miterlimit='1'");
        assert!(!dark(&bevel, 50, 13), "limit 1 < 1.89 bevels the join");
        assert!(dark(&bevel, 50, 22), "the join itself still paints");
        let roomy = sharp_join("stroke-miterlimit='2'");
        assert_eq!(roomy.data(), miter.data(), "limit 2 > 1.89 keeps the miter");
    }

    #[test]
    fn svg_group_dasharray_dashes_children() {
        let html = "<html><head><style>body{margin:0}</style></head><body>\
             <svg width='100' height='20'><g stroke-dasharray='10 10'>\
             <line x1='0' y1='10' x2='100' y2='10' stroke='black' stroke-width='4'/>\
             </g></svg></body></html>";
        let pm = render_html_cwd(html, 200.0);
        assert!(dark(&pm, 5, 10) && !dark(&pm, 15, 10) && dark(&pm, 25, 10));
    }


    // --- E74-M3: paint-order + non-scaling-stroke pixels ---

    fn rgb(pm: &Pixmap, x: u32, y: u32) -> (u8, u8, u8) {
        let p = pm.pixel(x, y).unwrap();
        (p.red(), p.green(), p.blue())
    }

    fn stroked_rect(extra: &str) -> Pixmap {
        // A red rect with a 10-wide blue stroke centred on its edge x=20
        // (the stroke spans x∈[15,25]; the fill starts at x=20).
        let html = format!(
            "<html><head><style>body{{margin:0}}</style></head><body>\
             <svg width='100' height='100'><rect x='20' y='20' width='60' height='60' \
             fill='#ff0000' stroke='#0000ff' stroke-width='10' {extra}/></svg></body></html>"
        );
        render_html_cwd(&html, 200.0)
    }

    #[test]
    fn svg_paint_order_stroke_paints_under_fill() {
        let normal = stroked_rect("");
        assert_eq!(rgb(&normal, 22, 50), (0, 0, 255), "inner half is stroke by default");
        assert_eq!(rgb(&normal, 17, 50), (0, 0, 255));
        let under = stroked_rect("paint-order='stroke'");
        assert_eq!(rgb(&under, 22, 50), (255, 0, 0), "fill covers the inner half");
        assert_eq!(rgb(&under, 17, 50), (0, 0, 255), "outer half still stroke");
        assert_eq!(stroked_rect("paint-order='normal'").data(), normal.data());
    }

    fn scaled_line(extra: &str) -> Pixmap {
        // viewBox scales user units ×10: a width-2 stroke is 20px unless
        // non-scaling. The line runs along device y=50.
        let html = format!(
            "<html><head><style>body{{margin:0}}</style></head><body>\
             <svg width='200' height='100' viewBox='0 0 20 10'>\
             <line x1='0' y1='5' x2='20' y2='5' stroke='black' stroke-width='2' {extra}/>\
             </svg></body></html>"
        );
        render_html_cwd(&html, 400.0)
    }

    #[test]
    fn svg_non_scaling_stroke_keeps_px_width() {
        let scaled = scaled_line("");
        assert!(dark(&scaled, 100, 42) && dark(&scaled, 100, 58), "20px wide");
        let fixed = scaled_line("vector-effect='non-scaling-stroke'");
        assert!(dark(&fixed, 100, 49) && dark(&fixed, 100, 50), "core still painted");
        assert!(!dark(&fixed, 100, 46) && !dark(&fixed, 100, 54), "only ~2px wide");
    }

    #[test]
    fn svg_non_scaling_stroke_dashes_in_px() {
        // Dash lengths are px too: 10px dashes, not 100px.
        let pm = scaled_line("vector-effect='non-scaling-stroke' stroke-dasharray='10 10'");
        assert!(dark(&pm, 5, 50) && !dark(&pm, 15, 50) && dark(&pm, 25, 50));
    }

    #[test]
    fn svg_non_scaling_stroke_gradient_follows_shape() {
        // A user-space gradient on a non-scaling stroke must still span the
        // shape (red at the left end, blue at the right), not device px 0..20.
        let html = "<html><head><style>body{margin:0}</style></head><body>\
             <svg width='200' height='100' viewBox='0 0 20 10'><defs>\
             <linearGradient id='g' gradientUnits='userSpaceOnUse' x1='0' y1='0' x2='20' y2='0'>\
             <stop offset='0' stop-color='#ff0000'/><stop offset='1' stop-color='#0000ff'/>\
             </linearGradient></defs>\
             <line x1='0' y1='5' x2='20' y2='5' stroke='url(#g)' stroke-width='4' \
             vector-effect='non-scaling-stroke'/></svg></body></html>";
        let pm = render_html_cwd(html, 400.0);
        let (lr, _, lb) = rgb(&pm, 10, 50);
        let (rr, _, rb) = rgb(&pm, 190, 50);
        assert!(lr > 200 && lb < 60, "left is red: {:?}", rgb(&pm, 10, 50));
        assert!(rb > 200 && rr < 60, "right is blue: {:?}", rgb(&pm, 190, 50));
    }

    /// E108-M4: a box outside the page that its transform brings into view.
    #[test]
    fn transforms_bring_content_from_outside_the_page() {
        let html = "<style>body{margin:0;height:200px} div{position:absolute;width:60px;height:40px}
             </style><div style='left:-60px;top:0;transform:translateX(60px);background:#f00'></div>
             <div style='left:-60px;top:60px;transform-origin:100% 50%;transform:rotate(180deg);
             background:#0f0'></div>
             <div style='left:0;top:1000px;width:400px;height:400px;transform-origin:0 -900px;
             transform:scale(.1);background:#00f'></div>
             <div style='left:100px;top:100px;overflow:hidden'><div style='transform:translateY(-3000px)'>
             <div style='top:3000px;background:#f0f'></div></div></div>";
        let pm = render_html_cwd(html, 400.0);
        assert_eq!(rgb(&pm, 30, 20), (255, 0, 0));
        assert_eq!([rgb(&pm, 30, 80), rgb(&pm, 70, 80)], [(0, 255, 0), (255, 255, 255)]);
        assert_eq!([rgb(&pm, 20, 210), rgb(&pm, 50, 210)], [(0, 0, 255), (255, 255, 255)]);
        assert_eq!(rgb(&pm, 130, 120), (255, 0, 255));
    }

    /// E108-M4: `gradientTransform`, `href` to another gradient, `spreadMethod`
    /// and the lowercase names a script or template may write.
    #[test]
    fn svg_gradient_transform_reference_and_spread() {
        let html = "<body style='margin:0'><svg width='200' height='100'><defs>\
             <lineargradient id='s'><stop offset='.5' stop-color='#f00'/>\
             <stop offset='.5' stop-color='#00f'/></lineargradient>\
             <lineargradient id='down' xlink:href='#s' gradienttransform='rotate(90)'></lineargradient>\
             <lineargradient id='twice' href='#s' x2='.5' spreadmethod='repeat'></lineargradient></defs>\
             <rect width='100' height='100' fill='url(#down)'/>\
             <rect x='100' width='100' height='100' fill='url(#twice)'/></svg>";
        let pm = render_html_cwd(html, 400.0);
        let (red, blue) = ((255, 0, 0), (0, 0, 255));
        assert_eq!([rgb(&pm, 10, 20), rgb(&pm, 90, 20), rgb(&pm, 10, 80)], [red, red, blue]);
        let stripes = [110, 140, 160, 190].map(|x| rgb(&pm, x, 50));
        assert_eq!(stripes, [red, blue, red, blue]);
    }

    // --- E75-M2: page info for the window shell ---

    fn page_info(html: &str) -> (Pixmap, PageInfo) {
        let base = Url::parse("http://example.com/dir/index.html").unwrap();
        render_page_at_prefs(html, &base, 400.0, &LocalLoader, 0.0, MediaPrefs::default())
    }

    #[test]
    fn page_info_title_and_links() {
        let (pm, info) = page_info(
            "<html><head><title> Hi </title></head><body>\
             <p>go <a href='a.html'>first link</a></p>\
             <p><a href='https://other.test/x'>second</a></p></body></html>",
        );
        assert_eq!(info.title.as_deref(), Some("Hi"));
        assert!(!info.animated);
        // Two words of one link on one line merge into a single rect.
        assert_eq!(info.links.len(), 2, "{:?}", info.links);
        assert_eq!(info.links[0].1.as_str(), "http://example.com/dir/a.html");
        assert_eq!(info.links[1].1.as_str(), "https://other.test/x");
        assert!(info.links[1].0.y > info.links[0].0.y);
        assert!(info.links[0].0.x > 0.0, "link starts after 'go '");
        for (r, _) in &info.links {
            assert!(r.width > 0.0 && r.height > 0.0, "{r:?}");
            assert!(r.x >= 0.0 && r.y >= 0.0, "{r:?}");
            assert!(r.x + r.width <= pm.width() as f32, "{r:?}");
            assert!(r.y + r.height <= pm.height() as f32, "{r:?}");
        }
    }

    #[test]
    fn page_info_wrapped_link_one_rect_per_line() {
        let (_, info) = page_info(
            "<html><body style='width:60px'>\
             <a href='/w'>aaaaaa bbbbbb cccccc</a></body></html>",
        );
        assert!(info.links.len() >= 2, "{:?}", info.links);
        assert!(info.links.iter().all(|(_, u)| u.path() == "/w"));
        assert!(info.links.windows(2).all(|w| w[1].0.y > w[0].0.y));
    }

    #[test]
    fn page_hit_focus_and_target() {
        let html = "<html><body><p id='p'>x <a href='#s' id='l'><b id='b'>bold</b></a></p>\
                    <div id='plain'>d</div><a name='s'>s</a></body></html>";
        let base = Url::parse("http://example.com/").unwrap();
        let page = Page::load(html, &base, 400.0, &LocalLoader, MediaPrefs::default());
        let (_, info) = page.render(400.0, 0.0);
        let id = |s| page.fragment_target(s).unwrap();
        // Innermost box under the bold text is the <b> (last containing entry).
        let (r, _) = *info.hit.iter().rfind(|(_, n)| *n == id("b")).unwrap();
        let (x, y) = (r.x + 1.0, r.y + 1.0);
        let inside = |q: &Rect| x >= q.x && x < q.x + q.width && y >= q.y && y < q.y + q.height;
        let top = info.hit.iter().rfind(|(q, _)| inside(q)).unwrap().1;
        assert_eq!(top, id("b"));
        // Clicking it focuses the enclosing link; a plain div focuses nothing.
        assert_eq!(page.focusable_ancestor(top), Some(id("l")));
        assert_eq!(page.focusable_ancestor(id("plain")), None);
        // Fragment → id first, then <a name>; unknown/empty → None.
        assert!(page.fragment_target("s").is_some());
        assert_eq!(page.fragment_target("nope"), None);
        assert_eq!(page.fragment_target(""), None);
    }

    #[test]
    fn page_next_focusable_order() {
        let base = Url::parse("http://example.com/").unwrap();
        let load = |html| Page::load(html, &base, 400.0, &LocalLoader, MediaPrefs::default());
        let page = load(
            "<html><body><a href='/a' id='a'>a</a><a id='nohref'>n</a>\
             <div id='d' tabindex='0'><button id='b'>b</button></div>\
             <span id='neg' tabindex='-1'>s</span><button id='off' disabled>o</button>\
             <input id='hid' type='hidden'><input id='i'><p id='plain'>p</p></body></html>",
        );
        let id = |s| page.fragment_target(s).unwrap();
        let order = ["a", "d", "b", "i"].map(id);
        // Forward from nothing → first, then document order, wrapping around.
        let mut cur = None;
        for want in order.iter().chain(&order[..1]) {
            cur = page.next_focusable(cur, false);
            assert_eq!(cur, Some(*want));
        }
        // Backward from nothing → last, then reverse order, wrapping around.
        let mut cur = None;
        for want in order.iter().rev().chain(&order[3..]) {
            cur = page.next_focusable(cur, true);
            assert_eq!(cur, Some(*want));
        }
        // E194-M1: from what Tab does not go to, it goes on from there.
        for (s, next, before) in [("nohref", 1, 0), ("neg", 3, 2), ("plain", 0, 3)] {
            assert_eq!(page.next_focusable(Some(id(s)), false), Some(order[next]));
            assert_eq!(page.next_focusable(Some(id(s)), true), Some(order[before]));
        }
        // By `tabindex`, each shadow tree and each slot for itself.
        let page = load(
            "<html><body><i id=z tabindex=0></i><i id=two tabindex=2></i><div id=host tabindex=1>\
             <template shadowrootmode=open><i id=in3 tabindex=3></i><slot tabindex=1></slot><i id=in0 tabindex=0></i></template>\
             <i id=s9 tabindex=9></i><i id=s1 tabindex=1></i></div><div tabindex=-1>\
             <template shadowrootmode=open><i id=never tabindex=0></i><i id=near tabindex=0></i></template></div>\
             <div><template shadowrootmode=open shadowrootdelegatesfocus><b id=pad></b><i id=d1 tabindex=-1></i></template></div></body></html>",
        );
        let id = |s| page.fragment_target(s).unwrap();
        let mut cur = None;
        for want in ["host", "s1", "s9", "in3", "in0", "two", "z", "host"] {
            cur = page.next_focusable(cur, false);
            assert_eq!(cur, Some(id(want)), "{want}");
        }
        assert_eq!(page.next_focusable(Some(id("never")), false), Some(id("near")));
        assert_eq!(page.focusable_ancestor(id("pad")), Some(id("d1")));
        let empty = load("<html><body><p>nothing</p></body></html>");
        assert_eq!(empty.next_focusable(None, false), None);
        assert_eq!(empty.next_focusable(None, true), None);
    }

    // E82-M3: the topmost box at a page point = the last hit entry containing it.
    fn top_at(info: &PageInfo, x: f32, y: f32) -> Option<NodeId> {
        let inside = |r: &Rect| x >= r.x && x < r.x + r.width && y >= r.y && y < r.y + r.height;
        info.hit.iter().rfind(|(r, _)| inside(r)).map(|h| h.1)
    }

    fn load_e82(body: &str) -> Page<'static> {
        let html = format!("<html><body style='margin:0'>{body}</body></html>");
        let base = Url::parse("http://example.com/").unwrap();
        Page::load(&html, &base, 200.0, LocalLoader, MediaPrefs::default())
    }

    #[test]
    fn page_hit_follows_paint_order() {
        let overlay = |extra: &str| {
            load_e82(&format!(
                "<div id='o' style='position:absolute;left:0;top:0;width:50px;height:50px;\
                 {extra}'></div><div id='s' style='width:100px;height:100px'></div>"
            ))
        };
        // First in the tree, but painted on top of the later sibling it covers.
        let page = overlay("z-index:1");
        let (_, info) = page.render(200.0, 0.0);
        let id = |s| page.fragment_target(s);
        assert_eq!(top_at(&info, 10.0, 10.0), id("o"));
        assert_eq!(top_at(&info, 70.0, 70.0), id("s"));
        // A negative z-index paints behind in-flow content.
        let page = overlay("z-index:-1");
        assert_eq!(top_at(&page.render(200.0, 0.0).1, 10.0, 10.0), page.fragment_target("s"));
        // pointer-events:none is never hit.
        let page = overlay("z-index:1;pointer-events:none");
        assert_eq!(top_at(&page.render(200.0, 0.0).1, 10.0, 10.0), page.fragment_target("s"));
    }

    // --- E83-M3: visibility ---
    #[test]
    fn page_visibility_hidden_paints_and_hits_nothing() {
        let body = |v: &str| {
            format!(
                "<div id='h' style='visibility:{v};width:100px;height:40px;background:red;\
                 border:5px solid blue;color:black;line-height:20px'>text\
                 <div id='k' style='visibility:visible;width:20px;height:10px;background:lime'>\
                 </div><a id='a' href='/x'>link</a></div>\
                 <div id='s' style='width:100px;height:20px;background:blue'></div>"
            )
        };
        let rect = |page: &Page, info: &PageInfo, id| {
            let n = page.fragment_target(id).unwrap();
            info.hit.iter().find(|h| h.1 == n).map(|h| h.0)
        };
        let shown = load_e82(&body("visible"));
        let (spm, sinfo) = shown.render(200.0, 0.0);
        assert_eq!(px(&spm, 2, 2), (0, 0, 255, 255));
        assert_eq!(sinfo.links.len(), 1);
        for v in ["hidden", "collapse"] {
            let page = load_e82(&body(v));
            let (pm, info) = page.render(200.0, 0.0);
            let k = rect(&page, &info, "k").expect("visible child is hit");
            // Only the visible child paints inside the hidden box's 110x50 rect.
            for y in 0..50 {
                for x in 0..110 {
                    let (fx, fy) = (x as f32, y as f32);
                    let in_k = fx >= k.x && fx < k.x + 20.0 && fy >= k.y && fy < k.y + 10.0;
                    let want = if in_k { (0, 255, 0, 255) } else { (255, 255, 255, 255) };
                    assert_eq!(px(&pm, x, y), want, "{v} at {x},{y}");
                }
            }
            // Layout is untouched: the sibling sits (and paints) where it did.
            assert_eq!(rect(&page, &info, "s"), rect(&shown, &sinfo, "s"));
            assert_eq!(px(&pm, 2, 52), (0, 0, 255, 255));
            assert_eq!(rect(&page, &info, "k"), rect(&shown, &sinfo, "k"));
            assert_eq!(rect(&page, &info, "h"), None, "{v}");
            assert!(rect(&shown, &sinfo, "h").is_some());
            assert!(info.links.is_empty(), "{:?}", info.links);
            assert_eq!(info.anchors.len(), sinfo.anchors.len());
        }
    }

    #[test]
    fn hidden_data_img_paints_nothing() {
        let b64 = png_2x2_base64();
        let html = format!(
            "<html><head><style>body{{margin:0}} img{{display:block;visibility:hidden}}</style>\
             </head><body><img src='data:image/png;base64,{b64}' width='4' height='4'></body></html>"
        );
        let pm = render_document(&html, &data_base(), 50.0, &RouterLoader::new());
        assert_eq!(pm.height(), 4, "still takes up its layout space");
        assert!(!has_color(&pm, |r, g, b| (r, g, b) != (255, 255, 255)));
    }

    #[test]
    fn page_hit_follows_transform() {
        let page = load_e82(
            "<div id='t' style='width:50px;height:50px;transform:translate(100px,0)'></div>",
        );
        let (_, info) = page.render(200.0, 0.0);
        let t = page.fragment_target("t");
        assert_eq!(top_at(&info, 120.0, 10.0), t);
        assert_ne!(top_at(&info, 10.0, 10.0), t);
    }

    #[test]
    fn page_scroll_by_moves_content_and_clamps() {
        let mut page = load_e82(
            "<div id='c' style='height:100px;overflow:auto'>\
             <div id='a' style='height:150px;background:blue'></div>\
             <div id='b' style='height:150px;background:red'></div></div>\
             <div id='after' style='height:100px'></div>",
        );
        let id = |page: &Page, s| page.fragment_target(s);
        let c = id(&page, "c").unwrap();
        assert!(!page.scroll_by(c, 0.0, 150.0), "no range before a render");
        let (idle, info) = page.render(200.0, 0.0);
        // `b` is laid out at y 150..300, outside the container's 100px box.
        assert_eq!(top_at(&info, 10.0, 50.0), id(&page, "a"));
        assert_eq!(top_at(&info, 10.0, 160.0), id(&page, "after"));
        assert!(!page.scroll_by(id(&page, "after").unwrap(), 0.0, 10.0), "not a scroller");

        assert!(page.scroll_by(c, 0.0, 150.0));
        let (scrolled, info) = page.render(200.0, 0.0);
        assert_eq!(top_at(&info, 10.0, 1.0), id(&page, "b"));
        assert_eq!(top_at(&info, 10.0, 160.0), id(&page, "after"));
        assert_ne!(idle.data(), scrolled.data());

        // The range is 300 - 100 = 200: the end clamps, and so does the start.
        assert!(page.scroll_by(c, 0.0, 1e6));
        assert!(!page.scroll_by(c, 0.0, 1e6));
        assert!(page.scroll_by(c, 0.0, -1e6));
        assert!(!page.scroll_by(c, 0.0, -1.0));
        assert_eq!(idle.data(), page.render(200.0, 0.0).0.data());
    }

    #[test]
    fn page_info_scrollers() {
        let page = load_e82(
            "<div id='o' style='height:100px;overflow:auto'>\
             <div id='i' style='height:80px;overflow:scroll'><div style='height:300px'></div>\
             </div><div style='height:300px'></div></div>\
             <div id='n' style='height:50px;overflow:auto'>fits</div>",
        );
        let (_, info) = page.render(200.0, 0.0);
        let id = |s| page.fragment_target(s).unwrap();
        // Innermost last; neither the non-overflowing box nor the root.
        let nodes: Vec<NodeId> = info.scrollers.iter().map(|s| s.1).collect();
        assert_eq!(nodes, [id("o"), id("i")]);
        let rect = |y, height| Rect { x: 0.0, y, width: 200.0, height };
        assert_eq!(info.scrollers[0].0, rect(0.0, 100.0));
        assert_eq!(info.scrollers[1].0, rect(0.0, 80.0));
    }

    #[cfg(feature = "js")] // E104-M5
    #[test]
    fn page_live_scroll_by_is_visible_to_scripts() {
        let html = "<html><body><div id='c' style='height:100px;overflow:auto' \
                    onclick=\"this.setAttribute('data-top', this.scrollTop)\">\
                    <div style='height:300px'></div></div></body></html>";
        let base = Url::parse("http://example.com/").unwrap();
        let prefs = MediaPrefs::default();
        let mut page = Page::load_live(html, &base, 200.0, std::rc::Rc::new(LocalLoader), prefs);
        let (idle, _) = page.render(200.0, 0.0);
        let c = page.fragment_target("c").unwrap();
        assert!(page.scroll_by(c, 0.0, 40.0));
        page.dispatch_event(c, "click");
        assert_eq!(page.doc.get_attribute(c, "data-top"), Some("40"));
        assert_ne!(idle.data(), page.render(200.0, 0.0).0.data());
    }

    // E77-M5: end to end — a `:hover` rule repaints through set_interaction.
    #[test]
    fn page_hover_changes_pixels() {
        let base = Url::parse("http://example.com/").unwrap();
        let load = |html| Page::load(html, &base, 200.0, &LocalLoader, MediaPrefs::default());
        let mut page = load(
            "<html><head><style>#b{width:50px;height:50px;background:blue}\
             #b:hover{background:red}</style></head><body><div id='b'></div></body></html>",
        );
        let (idle, info) = page.render(200.0, 0.0);
        let b = page.fragment_target("b").unwrap();
        assert!(info.hit.iter().any(|(_, n)| *n == b));
        let hover = Interaction {
            hover: Some(b),
            ..Default::default()
        };
        assert!(page.set_interaction(hover));
        let (hovered, _) = page.render(200.0, 0.0);
        assert_ne!(idle.data(), hovered.data());
        assert!(page.set_interaction(Interaction::default()));
        assert_eq!(idle.data(), page.render(200.0, 0.0).0.data());

        // No state-dependent rule → the shell is told not to bother re-rendering.
        let mut plain = load("<html><body><div id='b'>x</div></body></html>");
        assert!(!plain.set_interaction(hover));
    }

    // E78-M3: a click handler registered at load runs later and repaints.
    #[cfg(feature = "js")] // E104-M5
    #[test]
    fn page_live_click_handler_repaints() {
        let html = "<html><body><div id='b' style='width:50px;height:50px;background:blue' \
                    onclick=\"this.style.background='red'\"></div>\
                    <a id='l' href='x.html' onclick='event.preventDefault()'>l</a>\
                    </body></html>";
        let base = Url::parse("http://example.com/").unwrap();
        let prefs = MediaPrefs::default();
        let mut page = Page::load_live(html, &base, 200.0, std::rc::Rc::new(LocalLoader), prefs);
        let (idle, _) = page.render(200.0, 0.0);
        let (b, l) = (page.fragment_target("b").unwrap(), page.fragment_target("l").unwrap());
        assert_eq!(page.dispatch_event(b, "click"), (false, true));
        assert_ne!(idle.data(), page.render(200.0, 0.0).0.data());
        // preventDefault is reported; no DOM change → no re-render needed.
        assert_eq!(page.dispatch_event(l, "click"), (true, false));

        // A non-live page ignores events, and renders like the live one at load.
        let mut dead = Page::load(html, &base, 200.0, &LocalLoader, prefs);
        assert_eq!(dead.dispatch_event(b, "click"), (false, false));
        assert_eq!(idle.data(), dead.render(200.0, 0.0).0.data());
    }

    // E79-M5: timers run in real time through Page::advance.
    #[cfg(feature = "js")] // E104-M5
    #[test]
    fn page_advance_runs_timers_in_real_time() {
        let html = "<html><body><div id='b' style='height:20px;background:blue'></div><script>\
                    var n = 0, b = document.getElementById('b');\
                    setInterval(function(){ n++; b.setAttribute('data-n', n);\
                      if (n == 2) b.style.background = 'red'; }, 100);\
                    </script></body></html>";
        let base = Url::parse("http://example.com/").unwrap();
        let prefs = MediaPrefs::default();
        let mut page = Page::load_live(html, &base, 100.0, std::rc::Rc::new(LocalLoader), prefs);
        let (idle, _) = page.render(100.0, 0.0);
        assert!(!page.advance(0.05)); // nothing due yet
        assert!(page.advance(0.06)); // first tick (attribute only)
        assert_eq!(idle.data(), page.render(100.0, 0.0).0.data());
        assert!(page.advance(0.1)); // second tick repaints
        assert_ne!(idle.data(), page.render(100.0, 0.0).0.data());
        // A one-shot page has no clock.
        assert!(!Page::load(html, &base, 100.0, &LocalLoader, prefs).advance(1.0));
    }

    // E82-M5: mouse events reach scripts with coordinates.
    #[cfg(feature = "js")] // E104-M5
    #[test]
    fn page_dispatch_mouse_carries_coordinates() {
        let html = "<html><body><div id='b' style='height:20px;background:blue'></div><script>\
                    var b = document.getElementById('b');\
                    b.addEventListener('mousemove', function(e){\
                      if (e.clientX === 7 && e.clientY === 5 && e.pageY === 105 && e.button === 0)\
                        b.style.background = 'red'; });\
                    </script></body></html>";
        let base = Url::parse("http://example.com/").unwrap();
        let prefs = MediaPrefs::default();
        let mut page = Page::load_live(html, &base, 100.0, std::rc::Rc::new(LocalLoader), prefs);
        let b = page.fragment_target("b").unwrap();
        assert_eq!(page.dispatch_mouse(b, "mousemove", (1.0, 1.0), 0.0), (false, false));
        assert_eq!(page.dispatch_mouse(b, "mousemove", (7.0, 5.0), 100.0), (false, true));
        // A one-shot page has no handlers to reach.
        let mut dead = Page::load(html, &base, 100.0, &LocalLoader, prefs);
        assert_eq!(dead.dispatch_mouse(b, "mousemove", (7.0, 5.0), 100.0), (false, false));
    }

    #[test]
    fn page_info_anchors() {
        let (_, info) = page_info(
            "<html><body><h1 id='top'>T</h1><div style='height:500px'></div>\
             <p id='sec'>two words</p><a name='old'>x</a><a name=''>y</a></body></html>",
        );
        let names: Vec<&str> = info.anchors.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(names, ["top", "sec", "old"]);
        assert!(info.anchors[1].1 >= info.anchors[0].1 + 500.0);
    }

    #[test]
    fn page_info_empty_page() {
        let (_, info) = page_info("<html><body><p>plain <a>no href</a></p></body></html>");
        assert_eq!(info.title, None);
        assert!(info.links.is_empty());
        assert!(!info.animated);
    }

    #[test]
    fn page_info_animated() {
        let (_, info) = page_info(
            "<html><head><style>@keyframes c{from{opacity:0}to{opacity:1}}\
             div{animation:c 1s}</style></head><body><div>x</div></body></html>",
        );
        assert!(info.animated);
    }

    // --- E76-M2: retained page ---

    #[test]
    fn page_matches_render_page_at_prefs() {
        let html = "<html><head><title>T</title><style>p{color:green}</style></head>\
             <body><p>go <a href='a.html'>link</a></p></body></html>";
        let base = Url::parse("http://example.com/dir/index.html").unwrap();
        let (pm, info) = page_info(html);
        let page = Page::load(html, &base, 400.0, &LocalLoader, MediaPrefs::default());
        let (pm2, info2) = page.render(400.0, 0.0);
        assert_eq!(pm.data(), pm2.data());
        assert_eq!(info.title, info2.title);
        assert_eq!(info.links, info2.links);
    }

    #[cfg(feature = "js")] // E104-M5
    #[test]
    fn page_render_does_not_refetch_script_or_css() {
        /// Serves a script / a stylesheet by extension, recording every URL.
        struct Counting(std::cell::RefCell<Vec<String>>);
        impl ResourceLoader for Counting {
            fn fetch(&self, url: &Url) -> Result<starfish_net::Resource, LoadError> {
                self.0.borrow_mut().push(url.to_string());
                let body: &[u8] = if url.path().ends_with(".js") {
                    b"document.body.appendChild(document.createElement('hr'));"
                } else {
                    b"p{color:blue}"
                };
                Ok(starfish_net::Resource {
                    bytes: body.to_vec(),
                    content_type: None,
                    final_url: Some(url.clone()),
                    headers: Vec::new(),
                })
            }
        }
        let base = Url::parse("file:///x/index.html").unwrap();
        let html = "<html><head><link rel='stylesheet' href='theme.css'></head>\
             <body><p>hi</p><script src='app.js'></script></body></html>";
        let loader = Counting(Default::default());
        let page = Page::load(html, &base, 300.0, &loader, MediaPrefs::default());
        let loaded = loader.0.borrow().clone();
        assert!(loaded.iter().any(|u| u.ends_with("app.js")), "{loaded:?}");
        assert!(
            loaded.iter().any(|u| u.ends_with("theme.css")),
            "{loaded:?}"
        );
        let (pm, _) = page.render(300.0, 0.0);
        page.render(500.0, 0.0);
        assert!(
            has_color(&pm, |r, g, b| b > 120 && r < 80 && g < 80),
            "blue text present"
        );
        assert_eq!(*loader.0.borrow(), loaded, "render fetched nothing more");
    }

    #[cfg(feature = "js")] // E104-M5
    #[test]
    fn page_render_does_not_rerun_scripts() {
        let html = "<html><body><p>one</p><script>\
             var p = document.createElement('p'); p.textContent = 'two';\
             document.body.appendChild(p);</script></body></html>";
        let base = Url::parse("file:///x/index.html").unwrap();
        let page = Page::load(html, &base, 200.0, &LocalLoader, MediaPrefs::default());
        let (a, _) = page.render(200.0, 0.0);
        let (b, _) = page.render(200.0, 0.0);
        assert_eq!((a.width(), a.height()), (b.width(), b.height()));
        assert_eq!(a.data(), b.data());
        // The script did run (once): taller than the same page without it.
        let plain = "<html><body><p>one</p></body></html>";
        let plain = render_document(plain, &base, 200.0, &LocalLoader);
        assert!(a.height() > plain.height());
    }

    #[test]
    fn page_render_at_two_widths() {
        let base = Url::parse("file:///x/index.html").unwrap();
        let html = "<html><body><p>hi</p></body></html>";
        let page = Page::load(html, &base, 300.0, &LocalLoader, MediaPrefs::default());
        assert_eq!(page.render(300.0, 0.0).0.width(), 300);
        assert_eq!(page.render(520.0, 0.0).0.width(), 520);
    }

    // --- E77-M4: decoded images persist across renders ---

    #[test]
    fn page_render_decodes_each_image_once() {
        use base64::Engine as _;
        /// Serves the 2×2 PNG for every URL, recording each fetch.
        struct Counting(Vec<u8>, std::cell::RefCell<Vec<String>>);
        impl ResourceLoader for Counting {
            fn fetch(&self, url: &Url) -> Result<starfish_net::Resource, LoadError> {
                self.1.borrow_mut().push(url.to_string());
                Ok(starfish_net::Resource {
                    bytes: self.0.clone(),
                    content_type: None,
                    final_url: Some(url.clone()),
                    headers: Vec::new(),
                })
            }
        }
        let png = base64::engine::general_purpose::STANDARD
            .decode(png_2x2_base64())
            .unwrap();
        let base = Url::parse("file:///x/index.html").unwrap();
        let html = "<html><body style='margin:0'><img src='a.png' width='8' height='8' style='display:block'>\
             <div style='height:8px;background-image:url(b.png)'></div></body></html>";
        let loader = Counting(png, Default::default());
        let page = Page::load(html, &base, 300.0, &loader, MediaPrefs::default());
        let (first, _) = page.render(300.0, 0.0);
        let fetched = loader.1.borrow().clone();
        let mut sorted = fetched.clone();
        sorted.sort();
        assert_eq!(
            sorted,
            ["file:///x/a.png", "file:///x/b.png"],
            "one fetch per image"
        );
        // Both images are really painted (not broken): red TL of each.
        assert_eq!(px(&first, 0, 0), (255, 0, 0, 255));
        assert_eq!(px(&first, 0, 8), (255, 0, 0, 255));

        let (again, _) = page.render(300.0, 0.0);
        page.render(500.0, 0.0);
        assert_eq!(*loader.1.borrow(), fetched, "re-render fetched nothing");
        assert_eq!(first.data(), again.data());
        // The cached render equals a fresh page's render.
        let fresh = Page::load(html, &base, 300.0, &loader, MediaPrefs::default());
        assert_eq!(fresh.render(300.0, 0.0).0.data(), again.data());
    }

    // --- E79-M2: default actions + text entry ---

    fn live(html: &str) -> Page<'static> {
        let base = Url::parse("http://example.com/").unwrap();
        let loader = std::rc::Rc::new(LocalLoader);
        Page::load_live(html, &base, 200.0, loader, MediaPrefs::default())
    }

    fn attr<'p>(page: &'p Page, id: &str, name: &str) -> Option<&'p str> {
        page.doc.get_attribute(page.fragment_target(id).unwrap(), name)
    }

    /// E114-M1: the value of control `id` (its state, not its attribute).
    fn value(page: &Page, id: &str) -> String {
        page.doc.control_value(page.fragment_target(id).unwrap())
    }

    /// E114-M1: the checkedness of control `id`.
    fn checked(page: &Page, id: &str) -> bool {
        page.doc.checkedness(page.fragment_target(id).unwrap())
    }

    #[cfg(feature = "js")] // E104-M5
    #[test]
    fn activate_toggles_checkbox_for_pixels_and_scripts() {
        // E114-M1: scripts read the checkedness the renderer draws.
        let html = "<html><body><input type='checkbox' id='c'><button id='b' onclick=\"\
                    this.setAttribute('data-c', String(document.getElementById('c')\
                    .checked))\">b</button></body></html>";
        let mut page = live(html);
        let (c, b) = (page.fragment_target("c").unwrap(), page.fragment_target("b").unwrap());
        let (off, _) = page.render(200.0, 0.0);
        assert!(page.activate(c));
        assert!(checked(&page, "c"));
        let (on, _) = page.render(200.0, 0.0);
        assert_ne!(off.data(), on.data());
        page.dispatch_event(b, "click");
        assert_eq!(attr(&page, "b", "data-c"), Some("true"));
        assert!(page.activate(c));
        assert!(!checked(&page, "c"));
        page.dispatch_event(b, "click");
        assert_eq!(attr(&page, "b", "data-c"), Some("false"));

        // The non-live branch of `mutate`.
        let base = Url::parse("http://example.com/").unwrap();
        let mut dead = Page::load(html, &base, 200.0, &LocalLoader, MediaPrefs::default());
        assert_eq!(off.data(), dead.render(200.0, 0.0).0.data());
        assert!(dead.activate(c));
        assert_eq!(on.data(), dead.render(200.0, 0.0).0.data());
        // Not a control → nothing.
        assert!(!dead.activate(b));
    }

    #[test]
    fn activate_radio_clears_its_group() {
        let mut page = live(
            "<html><body><input type='radio' name='g' id='a' checked>\
             <input type='radio' name='g' id='b'><input type='radio' name='h' id='o' checked>\
             <form><input type='radio' name='g' id='f' checked></form>\
             <input type='radio' id='n1' checked><input type='radio' id='n2'></body></html>",
        );
        let id = |p: &Page, s| p.fragment_target(s).unwrap();
                assert!(page.activate(id(&page, "b")));
        assert!(checked(&page, "b") && !checked(&page, "a"));
        // Another name, another form: untouched.
        assert!(checked(&page, "o") && checked(&page, "f"));
        // Already checked → no change.
        assert!(!page.activate(id(&page, "b")));
        // Nameless radios are not a group.
        assert!(page.activate(id(&page, "n2")));
        assert!(checked(&page, "n1") && checked(&page, "n2"));
    }

    #[test]
    fn activate_label_forwards_to_its_control() {
        let mut page = live(
            "<html><body><input type='checkbox' id='c'><label id='l' for='c'>for</label>\
             <label id='w'><span id='s'>wrap</span><input type='checkbox' id='d'>\
             <a id='a' href='x.html'>terms</a></label>\
             <label id='t'>text <input id='i'></label>\
             <input type='checkbox' id='off' disabled><label id='lo' for='off'>x</label>\
             </body></html>",
        );
        let id = |p: &Page, s| p.fragment_target(s).unwrap();
                assert!(page.activate(id(&page, "l")));
        assert!(checked(&page, "c"));
        assert!(page.activate(id(&page, "w")));
        assert!(checked(&page, "d"));
        // A child of the label resolves to it; the checkbox itself toggles once.
        assert!(page.activate(id(&page, "s")));
        assert!(!checked(&page, "d"));
        assert!(page.activate(id(&page, "d")));
        assert!(checked(&page, "d"));
        // A link inside the label keeps the click; a text control has no
        // default action here.
        assert!(!page.activate(id(&page, "a")));
        assert!(!page.activate(id(&page, "t")));
        // Disabled: directly or through its label.
        assert!(!page.activate(id(&page, "off")));
        assert!(!page.activate(id(&page, "lo")));
        assert!(!checked(&page, "off"));
    }

    /// E157-M5.
    #[test]
    fn up_and_down_go_by_lines_in_a_textarea() {
        let nl = |c: &char| *c == '\n';
        let text: Vec<char> = "abcd\nef\n\nghi".chars().collect();
        let off = |at, down| line_off(&text, at, down, nl);
        assert_eq!([off(3, true), off(6, true), off(8, true), off(10, true)], [Some(7), Some(8), Some(9), None]);
        assert_eq!([off(12, false), off(8, false), off(6, false), off(2, false)], [Some(8), Some(5), Some(1), None]);
    }

    // E80-M2: event fields reach the listener through Page.
    #[cfg(feature = "js")] // E104-M5
    #[test]
    fn dispatch_event_with_passes_event_fields() {
        let mut page = live(
            "<html><body><input id='i'><a id='l' href='x.html'>l</a><script>\
             document.getElementById('i').addEventListener('keydown', function(e){\
               this.setAttribute('data-k', String(e.key)); });\
             document.getElementById('l').addEventListener('click', function(e){\
               e.preventDefault(); });</script></body></html>",
        );
        let (i, l) = (page.fragment_target("i").unwrap(), page.fragment_target("l").unwrap());
        assert_eq!(page.dispatch_event_with(i, "keydown", &[("key", "a")]), (false, true));
        assert_eq!(attr(&page, "i", "data-k"), Some("a"));
        // Without init the field keeps its default (E107-M4: KeyboardEvent.key
        // is ""); the outcome is reported as before.
        assert_eq!(page.dispatch_event(i, "keydown"), (false, true));
        assert_eq!(attr(&page, "i", "data-k"), Some(""));
        assert_eq!(page.dispatch_event(l, "click"), (true, false));
    }

    #[test]
    fn text_control_matches_insert_text() {
        let mut page = live(
            "<html><body><input id='text' type='text'><input id='none'>\
             <textarea id='area'></textarea><input id='cb' type='checkbox'>\
             <button id='btn'>b</button><div id='div'>d</div>\
             <input id='dis' disabled><input id='ro' readonly>\
             <textarea id='tro' readonly></textarea></body></html>",
        );
        let cases = [
            ("text", Some(false)),
            ("none", Some(false)),
            ("area", Some(true)),
            ("cb", None),
            ("btn", None),
            ("div", None),
            ("dis", None),
            ("ro", None),
            ("tro", None),
        ];
        for (s, kind) in cases {
            let n = page.fragment_target(s).unwrap();
            assert_eq!(page.text_control(n), kind, "{s}");
            assert_eq!(page.insert_text(n, "x"), kind.is_some(), "{s}");
        }
    }

    #[test]
    fn activation_target_resolves_the_checkable_control() {
        let mut page = live(
            "<html><body><input type='checkbox' id='c'><label id='l' for='c'>for</label>\
             <label><span id='s'>wrap</span><input type='checkbox' id='d'></label>\
             <input type='checkbox' id='off' disabled><label id='lo' for='off'>x</label>\
             <div id='p'>plain</div></body></html>",
        );
        let id = |p: &Page, s| p.fragment_target(s).unwrap();
        let (c, d) = (id(&page, "c"), id(&page, "d"));
        assert_eq!(page.activation_target(c), Some(c));
        assert_eq!(page.activation_target(id(&page, "l")), Some(c));
        assert_eq!(page.activation_target(id(&page, "s")), Some(d));
        for s in ["off", "lo", "p"] {
            assert_eq!(page.activation_target(id(&page, s)), None, "{s}");
            assert!(!page.activate(id(&page, s)), "{s}");
        }
        // Some ⇒ activating toggles that control.
        assert!(page.activate(id(&page, "s")));
        assert!(checked(&page, "d"));
        assert!(page.activate(id(&page, "l")));
        assert!(checked(&page, "c"));
    }

    #[cfg(feature = "js")] // E104-M5
    #[test]
    fn insert_text_edits_inputs_and_textareas() {
        let html = "<html><body><input id='i' value='a'><input id='m' maxlength='3' value='ab'>\
                    <input id='ro' readonly><input id='dis' disabled>\
                    <input id='cb' type='checkbox'><textarea id='t'>x</textarea><p id='p'>p</p>\
                    <button id='b' onclick=\"this.setAttribute('data-v', \
                    document.getElementById('i').value + '|' + \
                    document.getElementById('t').value)\">b</button></body></html>";
        let mut page = live(html);
        let id = |p: &Page, s| p.fragment_target(s).unwrap();
        let (before, _) = page.render(200.0, 0.0);
        // Newlines never enter an <input>; a <textarea> keeps them (not `\r`).
        // (The caret is at the start until something moves it.)
        for s in ["i", "t", "m"] {
            page.move_caret(id(&page, s), CaretMove::End);
        }
        assert!(page.insert_text(id(&page, "i"), "b\r\nc"));
        assert_eq!(value(&page, "i"), "abc");
        assert_ne!(before.data(), page.render(200.0, 0.0).0.data());
        assert!(!page.insert_text(id(&page, "i"), "\n"));
        assert!(page.insert_text(id(&page, "t"), "\r\ny"));
        let t = id(&page, "t");
        assert_eq!(starfish_layout::textarea_value(&page.doc, t), "x\ny");
        page.dispatch_event(id(&page, "b"), "click");
        assert_eq!(attr(&page, "b", "data-v"), Some("abc|x\ny"));
        // maxlength counts chars and truncates the insertion.
        assert!(page.insert_text(id(&page, "m"), "한글"));
        assert_eq!(value(&page, "m"), "ab한");
        assert!(!page.insert_text(id(&page, "m"), "z"));
        for s in ["ro", "dis", "cb", "p"] {
            assert!(!page.insert_text(id(&page, s), "z"), "{s}");
            assert!(!page.delete_backward(id(&page, s)), "{s}");
        }

        let base = Url::parse("http://example.com/").unwrap();
        let mut dead = Page::load(html, &base, 200.0, &LocalLoader, MediaPrefs::default());
        dead.move_caret(id(&dead, "i"), CaretMove::End);
        assert!(dead.insert_text(id(&dead, "i"), "bc"));
        assert_eq!(value(&dead, "i"), "abc");
    }

    #[test]
    fn delete_backward_removes_one_char() {
        let mut page = live(
            "<html><body><input id='i' value='a한'><textarea id='t'>xy</textarea></body></html>",
        );
        let (i, t) = (page.fragment_target("i").unwrap(), page.fragment_target("t").unwrap());
        assert!(!page.delete_backward(i), "the caret is at the start");
        assert!(page.move_caret(i, CaretMove::End) && page.move_caret(t, CaretMove::End));
        assert!(page.delete_backward(i));
        assert_eq!(value(&page, "i"), "a");
        assert!(page.delete_backward(i));
        assert_eq!(value(&page, "i"), "");
        assert!(!page.delete_backward(i));
        let (two, _) = page.render(200.0, 0.0);
        assert!(page.delete_backward(t));
        assert_eq!(starfish_layout::textarea_value(&page.doc, t), "x");
        assert_ne!(two.data(), page.render(200.0, 0.0).0.data());
        assert!(page.delete_backward(t));
        assert!(!page.delete_backward(t));
    }

    #[test]
    fn activate_drives_checked_selector() {
        let mut page = live(
            "<html><head><style>span{display:block;width:50px;height:50px;background:blue}\
             #c:checked + span{background:red}</style></head><body>\
             <input type='checkbox' id='c'><span></span></body></html>",
        );
        let red = |p: &Page| {
            has_color(&p.render(200.0, 0.0).0, |r, g, b| r > 200 && g < 50 && b < 50)
        };
        assert!(!red(&page));
        assert!(page.activate(page.fragment_target("c").unwrap()));
        assert!(red(&page));
    }

    // --- E81-M3: form submission URLs ---

    // E143-M7
    #[test]
    fn a_link_of_another_type_is_no_sheet() {
        let html = "<link rel=stylesheet type='text/css'><link rel=stylesheet type=Text/CSS>\
            <link rel=stylesheet><link rel=stylesheet type=text/less><link rel=icon>";
        let doc = starfish_html::parse(html);
        let links = subtree(&doc, doc.root()).into_iter();
        let links = links.filter(|&n| doc.tag_name(n) == Some("link"));
        let sheets: Vec<bool> = links.map(|n| links_sheet(&doc, n)).collect();
        assert_eq!(sheets, [true, true, true, false, false]);
    }

    /// `form_submission` at `#id` of `html` loaded at `/dir/page.html?old=1`.
    fn submission(html: &str, id: &str) -> Option<String> {
        let base = Url::parse("http://example.com/dir/page.html?old=1").unwrap();
        let page = Page::load(html, &base, 200.0, &LocalLoader, MediaPrefs::default());
        page.form_submission(page.fragment_target(id).unwrap()).map(String::from)
    }

    #[test]
    fn form_submission_collects_successful_controls() {
        let html = "<html><body><form action='/s'><input id='q' name='q' value='hi'>\
            <input type='checkbox' name='c1' checked><input type='checkbox' name='c2'>\
            <input type='checkbox' name='c3' value='v' checked>\
            <input type='radio' name='r' value='a'><input type='radio' name='r' value='b' checked>\
            <input type='hidden' name='h' value='x'><textarea name='t'>l1\nl2</textarea>\
            <select name='s'><option value='1'>one</option><option selected> two </option></select>\
            <select name='m' multiple><option value='a' selected>A</option>\
            <option value='b'>B</option><option value='c' selected>C</option></select>\
            <select name='f'><option value='first'>F</option><option>G</option></select>\
            <select name='e'></select><select name='none' multiple><option>N</option></select>\
            <input name='dis' value='d' disabled><input value='nameless'>\
            <input type='file' name='fl'><input type='reset' name='rs' value='r'>\
            <input type='button' name='ib' value='b'><input name='empty'>\
            <button id='b1' name='go' value='1'><span id='sp'>Go</span></button>\
            <input type='submit' id='b2' name='go' value='2'><button id='b3'>plain</button>\
            <input type='image' id='b4' name='img'>\
            </form></body></html>";
        let data = "http://example.com/s?q=hi&c1=on&c3=v&r=b&h=x&t=l1%0D%0Al2&s=two&m=a&m=c\
                    &f=first&fl=&empty=";
        // Only the clicked submit button contributes its name/value.
        assert_eq!(submission(html, "b1"), Some(format!("{data}&go=1")));
        // E108-M1: `form.submit()`.
        let plain = "<form id=f action=/s><input name=q value=h><button name=go>b</button></form>";
        assert_eq!(submission(plain, "f").as_deref(), Some("http://example.com/s?q=h"));
        assert_eq!(submission(html, "sp"), Some(format!("{data}&go=1")));
        assert_eq!(submission(html, "b2"), Some(format!("{data}&go=2")));
        assert_eq!(submission(html, "b4"), Some(format!("{data}&img.x=0&img.y=0")));
        // A nameless button, or Enter in the text input: no button value.
        assert_eq!(submission(html, "b3"), Some(data.to_string()));
        assert_eq!(submission(html, "q"), Some(data.to_string()));
    }

    #[test]
    fn form_submission_none_when_nothing_submits() {
        let html = "<html><body><form method='POST'><input id='pi' name='a'>\
            <button id='pb'>b</button></form>\
            <form method='dialog'><button id='db'>b</button></form>\
            <input id='lone' name='a'><button id='loneb'>b</button>\
            <form method='bogus'><input name='a' value='1'><button type='button' id='tb'>b</button>\
            <button type='reset' id='rb'>b</button><button id='off' disabled>b</button>\
            <input type='submit' id='ioff' disabled><input type='checkbox' id='cb' name='c'>\
            <textarea id='ta' name='t'></textarea><div id='div'>d</div>\
            <button type='bogus' id='ok'>b</button></form></body></html>";
        for id in ["pi", "pb", "db", "lone", "loneb", "tb", "rb", "off", "ioff", "cb", "ta", "div"] {
            assert_eq!(submission(html, id), None, "{id}");
        }
        // Invalid `method` / button `type` fall back to get / submit.
        let url = "http://example.com/dir/page.html?a=1&t=";
        assert_eq!(submission(html, "ok"), Some(url.to_string()));
    }

    #[test]
    fn form_submission_action_and_encoding() {
        let form = |open: &str| {
            let html = format!(
                "<html><body><{open}><input name='q' value='a b&amp;c=한'>\
                 <button id='b'>b</button></form></body></html>"
            );
            submission(&html, "b").unwrap()
        };
        let q = "q=a+b%26c%3D%ED%95%9C";
        // Relative to the base; the action's query is replaced, its fragment kept.
        let url = form("form action='sub/r.html?drop=1#frag'");
        assert_eq!(url, format!("http://example.com/dir/sub/r.html?{q}#frag"));
        assert_eq!(form("form action='http://other.test/x'"), format!("http://other.test/x?{q}"));
        // Missing / empty action → the base URL.
        assert_eq!(form("form"), format!("http://example.com/dir/page.html?{q}"));
        assert_eq!(form("form action=''"), format!("http://example.com/dir/page.html?{q}"));
        // Empty data set → no `?` at all.
        let empty = "<html><body><form action='x?y=1#f'><input value='nameless'>\
                     <button id='b'>b</button></form></body></html>";
        assert_eq!(submission(empty, "b"), Some("http://example.com/dir/x#f".to_string()));
    }

    #[test]
    fn form_submission_reflects_typed_and_toggled_state() {
        let mut page = live(
            "<html><body><form action='/find'><input id='q' name='q'>\
             <input type='checkbox' id='c' name='c'><input type='radio' id='r1' name='r' \
             value='1' checked><input type='radio' id='r2' name='r' value='2'>\
             <textarea id='t' name='t'></textarea><button id='b'>b</button></form></body></html>",
        );
        let id = |p: &Page, s| p.fragment_target(s).unwrap();
        let url = |p: &Page| p.form_submission(id(p, "b")).map(String::from).unwrap();
        assert_eq!(url(&page), "http://example.com/find?q=&r=1&t=");
        assert!(page.insert_text(id(&page, "q"), "a b"));
        assert!(page.insert_text(id(&page, "t"), "x\ny"));
        assert!(page.activate(id(&page, "c")));
        assert!(page.activate(id(&page, "r2")));
        assert_eq!(url(&page), "http://example.com/find?q=a+b&c=on&r=2&t=x%0D%0Ay");
    }

    // --- E85-M4: POST form submission ---

    /// `form_request` at `#id` of `html` loaded at `/dir/page.html?old=1`:
    /// (URL, POST body).
    fn request(html: &str, id: &str) -> Option<(String, Option<String>)> {
        let base = Url::parse("http://example.com/dir/page.html?old=1").unwrap();
        let page = Page::load(html, &base, 200.0, &LocalLoader, MediaPrefs::default());
        let s = page.form_request(page.fragment_target(id).unwrap())?;
        let body = s.post.map(|(content_type, body)| {
            assert_eq!(content_type, "application/x-www-form-urlencoded");
            String::from_utf8(body).unwrap()
        });
        Some((s.url.into(), body))
    }

    #[test]
    fn form_request_posts_the_data_set_as_the_body() {
        let html = "<html><body><form method=post action='/submit?keep=1#f'>\
            <input id='q' name='q' value='hi there'><input type='checkbox' name='c' checked>\
            <textarea name='t'>l1\nl2</textarea><button id='b' name='via' value='btn'>b</button>\
            <button id='g' formmethod='GET' name='via' value='get'>g</button>\
            <button id='a' formaction='other?x=1' formmethod='bogus'>a</button>\
            </form></body></html>";
        let data = "q=hi+there&c=on&t=l1%0D%0Al2";
        // The action's query and fragment are kept; the data set is the body.
        let url = "http://example.com/submit?keep=1#f".to_string();
        assert_eq!(request(html, "b"), Some((url.clone(), Some(format!("{data}&via=btn")))));
        // Enter in the text input: no submitter pair.
        assert_eq!(request(html, "q"), Some((url, Some(data.to_string()))));
        // `formmethod=get` (or an invalid one) on the button: a GET URL.
        let get = format!("http://example.com/submit?{data}&via=get#f");
        assert_eq!(request(html, "g"), Some((get, None)));
        assert_eq!(request(html, "a"), Some((format!("http://example.com/dir/other?{data}"), None)));
        // `form_submission` still only answers for GET.
        assert_eq!(submission(html, "b"), None);
        assert_eq!(submission(html, "g"), request(html, "g").map(|r| r.0));
    }

    #[test]
    fn form_request_method_and_action_overrides() {
        let html = "<html><body><form action='/s?drop=1'><input id='i' name='a' value='한 b' \
            formmethod='post'><button id='p' formmethod=' Post ' formaction='/p?keep=1'>p</button>\
            <button id='d' formmethod='dialog'>d</button><button id='g'>g</button></form>\
            <form method='POST'><button id='up'>u</button></form>\
            <form method='dialog'><button id='dl'>d</button></form></body></html>";
        let body = Some("a=%ED%95%9C+b".to_string());
        // `formmethod=post` on the button of a GET form, with its `formaction`.
        assert_eq!(request(html, "p"), Some(("http://example.com/p?keep=1".to_string(), body)));
        // Not a submit button: its `formmethod` is ignored.
        let get = "http://example.com/s?a=%ED%95%9C+b".to_string();
        assert_eq!(request(html, "i"), Some((get.clone(), None)));
        assert_eq!(request(html, "g"), Some((get, None)));
        // Uppercase `method`, no action, empty data set: the base URL, empty body.
        let base = "http://example.com/dir/page.html?old=1".to_string();
        assert_eq!(request(html, "up"), Some((base, Some(String::new()))));
        assert_eq!(request(html, "d"), None);
        assert_eq!(request(html, "dl"), None);
    }

    #[test]
    fn form_request_of_get_forms_matches_form_submission() {
        let html = "<html><body><form action='sub/r.html?drop=1#frag'>\
            <input id='q' name='q' value='a b&amp;c=한'><input type='radio' name='r' value='1' \
            checked><select name='s'><option>one</option></select>\
            <button id='b' name='go' value='1'>b</button></form>\
            <form><input value='nameless'><button id='e'>e</button></form></body></html>";
        for id in ["q", "b", "e"] {
            let url = submission(html, id);
            assert!(url.is_some(), "{id}");
            assert_eq!(request(html, id), url.map(|u| (u, None)), "{id}");
        }
    }

    // --- E83-M2: caret geometry ---

    /// Render with `id` focused: (its caret, its hit box).
    fn caret_of(page: &mut Page, id: &str) -> (Option<Rect>, Rect) {
        let n = page.fragment_target(id).unwrap();
        page.set_interaction(Interaction { focus: Some(n), ..Default::default() });
        let (_, info) = page.render(200.0, 0.0);
        (info.caret, info.hit.iter().rfind(|h| h.1 == n).unwrap().0)
    }

    /// The caret x of `#i` after typing `text` into it.
    fn caret_x_after(body: &str, text: &str) -> f32 {
        let mut page = load_e82(body);
        let i = page.fragment_target("i").unwrap();
        page.move_caret(i, CaretMove::End);
        page.insert_text(i, text);
        caret_of(&mut page, "i").0.unwrap().x
    }

    #[test]
    fn caret_only_for_focused_editable_text_controls() {
        let mut page = load_e82(
            "<input id='i'><input id='cb' type='checkbox'><div id='d' tabindex='0'>d</div>\
             <input id='dis' disabled><input id='ro' readonly value='x'>\
             <input id='gone' style='display:none'>",
        );
        assert_eq!(page.render(200.0, 0.0).1.caret, None, "no focus");
        for id in ["cb", "d", "dis", "ro"] {
            assert_eq!(caret_of(&mut page, id).0, None, "{id}");
        }
        let gone = page.fragment_target("gone");
        page.set_interaction(Interaction { focus: gone, ..Default::default() });
        assert_eq!(page.render(200.0, 0.0).1.caret, None, "not rendered");
        assert!(caret_of(&mut page, "i").0.is_some());
    }

    #[test]
    fn caret_follows_the_input_value() {
        let mut page = load_e82("<input id='i' placeholder='placeholder text'>");
        let i = page.fragment_target("i").unwrap();
        let (empty, hit) = caret_of(&mut page, "i");
        let empty = empty.unwrap();
        // At the left content edge (the placeholder does not move it), on the
        // text line inside the box.
        assert!(empty.x >= hit.x && empty.x < hit.x + 20.0, "{empty:?} in {hit:?}");
        assert!(empty.width == 1.0 && empty.height > 0.0);
        assert!(empty.y >= hit.y && empty.y + empty.height <= hit.y + hit.height);

        page.insert_text(i, "abc");
        let abc = caret_of(&mut page, "i").0.unwrap();
        assert!(abc.x > empty.x);
        assert_eq!((abc.y, abc.height), (empty.y, empty.height));
        page.insert_text(i, "def");
        assert!(caret_of(&mut page, "i").0.unwrap().x > abc.x);
        for _ in 0..6 {
            page.delete_backward(i);
        }
        assert_eq!(caret_of(&mut page, "i").0, Some(empty));

        // A value wider than the control: the caret stops at the right edge.
        page.insert_text(i, &"W".repeat(200));
        let (long, hit) = caret_of(&mut page, "i");
        assert!(long.unwrap().x > abc.x && long.unwrap().x <= hit.x + hit.width);
    }

    #[test]
    fn caret_measures_the_displayed_glyphs() {
        let text = "<input id='i'>";
        assert!(caret_x_after(text, "WWW") > caret_x_after(text, "iii"));
        // A password shows one bullet per character, whatever was typed.
        let password = "<input id='i' type='password'>";
        assert_eq!(caret_x_after(password, "WWW"), caret_x_after(password, "iii"));
        assert!(caret_x_after(password, "iii") > caret_x_after(password, ""));
        // letter-spacing is part of the painted advance.
        let spaced = "<input id='i' style='letter-spacing:5px'>";
        assert!(caret_x_after(spaced, "iii") > caret_x_after(text, "iii") + 9.0);
    }

    #[test]
    fn caret_sits_on_the_last_textarea_line() {
        let mut page = load_e82("<textarea id='t' rows='4'></textarea>");
        let t = page.fragment_target("t").unwrap();
        let start = caret_of(&mut page, "t").0.unwrap();
        page.insert_text(t, "a");
        let a = caret_of(&mut page, "t").0.unwrap();
        assert!(a.x > start.x && a.y == start.y);
        page.insert_text(t, "\nb");
        let b = caret_of(&mut page, "t").0.unwrap();
        assert!(b.y > a.y && b.x > start.x);
        page.insert_text(t, "\n");
        let (c, hit) = caret_of(&mut page, "t");
        let c = c.unwrap();
        assert_eq!(c.x, start.x);
        assert!((c.y - b.y - (b.y - a.y)).abs() < 0.01, "one more line down");
        assert!(c.y + c.height <= hit.y + hit.height);
        // Lines past the control's box are clipped away.
        page.insert_text(t, "\n\n\n\n");
        assert_eq!(caret_of(&mut page, "t").0, None);
    }

    // E84-M6: the caret follows the painter's soft wraps.
    #[test]
    fn caret_follows_a_soft_wrap() {
        let mut page = load_e82("<textarea id='t' rows='4' style='width:60px'></textarea>");
        let t = page.fragment_target("t").unwrap();
        page.insert_text(t, "aaaa");
        let one = caret_of(&mut page, "t").0.unwrap();
        page.insert_text(t, " bbbb cccc dddd");
        let wrapped = caret_of(&mut page, "t").0.unwrap();
        assert!(wrapped.y > one.y, "the value wrapped onto lower lines");
        // A click on the first line lands in the first word.
        assert!(page.place_caret(t, (one.x, one.y + 1.0)));
        page.insert_text(t, "X");
        assert!(starfish_layout::textarea_value(&page.doc, t).starts_with("aaaaX"));
    }

    #[test]
    fn caret_follows_scroll_and_clip() {
        let mut page = load_e82(
            "<div id='c' style='height:100px;overflow:auto'><div style='height:50px'></div>\
             <input id='i' value='ab'><div style='height:300px'></div></div>",
        );
        let c = page.fragment_target("c").unwrap();
        let (before, hit_before) = caret_of(&mut page, "i");
        assert!(page.scroll_by(c, 0.0, 20.0));
        let (after, hit_after) = caret_of(&mut page, "i");
        let (before, after) = (before.unwrap(), after.unwrap());
        assert_eq!(before.y - after.y, 20.0);
        assert_eq!(hit_before.y - hit_after.y, 20.0);
        assert_eq!(before.x, after.x);
        // Scrolled out of the container: clipped away.
        assert!(page.scroll_by(c, 0.0, 200.0));
        assert_eq!(page.render(200.0, 0.0).1.caret, None);
    }

    #[test]
    fn caret_is_not_painted() {
        let mut page = load_e82("<input id='i' value='abc'>");
        let (idle, _) = page.render(200.0, 0.0);
        assert!(caret_of(&mut page, "i").0.is_some());
        assert_eq!(idle.data(), page.render(200.0, 0.0).0.data());
    }

    // --- E84-M2: caret offset ---

    /// The caret x of `id`, rendered focused.
    fn cx(page: &mut Page, id: &str) -> f32 {
        caret_of(page, id).0.unwrap().x
    }

    #[test]
    fn caret_offset_edits_in_the_middle() {
        let mut page = load_e82("<input id='i'><p id='p'>p</p><input id='ro' readonly>");
        let i = page.fragment_target("i").unwrap();
        let empty = cx(&mut page, "i");
        page.insert_text(i, "ab");
        let ab = cx(&mut page, "i");
        page.insert_text(i, "c");
        let abc = cx(&mut page, "i");
        assert!(page.move_caret(i, CaretMove::Left));
        assert_eq!(cx(&mut page, "i"), ab);
        assert!(page.insert_text(i, "X"));
        assert_eq!(value(&page, "i"), "abXc");
        let after_x = cx(&mut page, "i");
        assert!(after_x > ab && after_x < caret_x_after("<input id='i'>", "abXc"));
        // Backspace removes the X before the caret, Delete the c after it.
        assert!(page.delete_backward(i));
        assert_eq!(value(&page, "i"), "abc");
        assert_eq!(cx(&mut page, "i"), ab);
        assert!(page.delete_forward(i));
        assert_eq!(value(&page, "i"), "ab");
        assert!(!page.delete_forward(i), "at the end");

        page.insert_text(i, "c");
        assert!(page.move_caret(i, CaretMove::Home));
        assert_eq!(cx(&mut page, "i"), empty);
        assert!(!page.move_caret(i, CaretMove::Left) && !page.move_caret(i, CaretMove::Home));
        assert!(!page.delete_backward(i), "at the start");
        assert_eq!(value(&page, "i"), "abc");
        assert!(page.move_caret(i, CaretMove::Right));
        assert!(page.move_caret(i, CaretMove::End));
        assert_eq!(cx(&mut page, "i"), abc);
        assert!(!page.move_caret(i, CaretMove::Right) && !page.move_caret(i, CaretMove::End));

        for id in ["p", "ro"] {
            let n = page.fragment_target(id).unwrap();
            assert!(!page.move_caret(n, CaretMove::Left), "{id}");
            assert!(!page.delete_forward(n) && !page.place_caret(n, (0.0, 0.0)), "{id}");
        }
    }

    #[test]
    fn caret_offset_counts_chars_and_mask_glyphs() {
        let mut page = load_e82("<input id='i' value='한글a'><input id='p' type='password'>");
        let (i, p) = (page.fragment_target("i").unwrap(), page.fragment_target("p").unwrap());
        assert!(page.move_caret(i, CaretMove::Right));
        assert!(page.insert_text(i, "b"));
        assert_eq!(value(&page, "i"), "한b글a");
        assert!(page.delete_forward(i) && page.delete_backward(i) && page.delete_backward(i));
        assert_eq!(value(&page, "i"), "a");

        // A password caret steps over one bullet per character.
        page.insert_text(p, "Wi");
        let two = cx(&mut page, "p");
        assert!(page.move_caret(p, CaretMove::Left));
        let one = cx(&mut page, "p");
        assert!(page.move_caret(p, CaretMove::Left));
        let none = cx(&mut page, "p");
        assert!(one > none && (two - one - (one - none)).abs() < 0.01, "{none} {one} {two}");
    }

    #[test]
    fn caret_offset_past_a_shortened_value_is_the_end() {
        let mut page = load_e82("<input id='i' value='abcdefg'>");
        let i = page.fragment_target("i").unwrap();
        assert!(page.move_caret(i, CaretMove::End));
        assert!(page.move_caret(i, CaretMove::Left) && page.move_caret(i, CaretMove::Left));
        assert_eq!(page.doc.text_selection(i).map(|s| s.end), Some(5)); // E101-M3
        assert!(page.mutate(|doc| doc.set_attribute(i, "value", "ab")));
        assert_eq!(cx(&mut page, "i"), caret_x_after("<input id='i'>", "ab"));
        assert!(!page.delete_forward(i) && !page.move_caret(i, CaretMove::Right));
        assert!(page.insert_text(i, "c"));
        assert_eq!(value(&page, "i"), "abc");
    }

    #[test]
    fn place_caret_picks_the_nearest_boundary() {
        let mut page = load_e82("<input id='i'><input id='o' value='xyz'>");
        let (i, o) = (page.fragment_target("i").unwrap(), page.fragment_target("o").unwrap());
        page.insert_text(i, "abc");
        assert!(!page.place_caret(i, (0.0, 0.0)), "nothing rendered yet");
        page.delete_backward(i);
        let (ab, hit) = caret_of(&mut page, "i");
        let (ab, y) = (ab.unwrap(), hit.y + hit.height / 2.0);
        page.insert_text(i, "c");
        let abc = cx(&mut page, "i");
        assert!(!page.place_caret(o, (0.0, y)), "not the focused control");

        assert!(page.place_caret(i, (hit.x, y)));
        assert_eq!(page.doc.text_selection(i).map(|s| s.end), Some(0)); // E101-M3
        assert!(!page.place_caret(i, (hit.x, y)), "already there");
        assert!(page.place_caret(i, (ab.x, y)));
        assert_eq!(page.doc.text_selection(i).map(|s| s.end), Some(2)); // E101-M3
        assert_eq!(cx(&mut page, "i"), ab.x);
        assert!(page.place_caret(i, (ab.x + (abc - ab.x) * 0.9, y)), "nearer the end");
        assert!(page.place_caret(i, (ab.x, y)));
        assert!(page.place_caret(i, (1000.0, y)));
        assert_eq!(cx(&mut page, "i"), abc);
        page.insert_text(i, "d");
        assert_eq!(value(&page, "i"), "abcd");
    }

    #[test]
    fn a_click_at_the_end_tells_scripts_where_the_caret_is() {
        // E108-M6: scripts read no selection yet as 0, not the end.
        let mut page = load_e82("<input id='o' value='xyz'>");
        let o = page.fragment_target("o").unwrap();
        let (_, hit) = caret_of(&mut page, "o");
        assert!(page.doc.text_selection(o).is_none());
        assert!(page.place_caret(o, (1000.0, hit.y + hit.height / 2.0)));
        assert_eq!(page.doc.text_selection(o).map(|s| s.end), Some(3));
    }

    #[test]
    fn caret_offset_follows_textarea_lines() {
        let mut page = load_e82("<textarea id='t' rows='4'></textarea>");
        let t = page.fragment_target("t").unwrap();
        let start = caret_of(&mut page, "t").0.unwrap();
        page.insert_text(t, "ab");
        let ab = caret_of(&mut page, "t").0.unwrap();
        page.insert_text(t, "\ncd");
        let cd = caret_of(&mut page, "t").0.unwrap();
        assert!(cd.y > ab.y);

        // Home / End stay on the caret's line.
        assert!(page.move_caret(t, CaretMove::Home));
        assert_eq!(caret_of(&mut page, "t").0.unwrap(), Rect { x: start.x, ..cd });
        assert!(page.move_caret(t, CaretMove::Left), "onto the first line");
        assert_eq!(caret_of(&mut page, "t").0.unwrap(), ab);
        assert!(!page.move_caret(t, CaretMove::End), "already at the end of line 1");
        assert!(page.move_caret(t, CaretMove::Home));
        assert_eq!(caret_of(&mut page, "t").0.unwrap(), start);
        assert!(page.move_caret(t, CaretMove::End));
        assert_eq!(caret_of(&mut page, "t").0.unwrap(), ab);

        // A click picks the line by y, clamped to the first / last one.
        assert!(page.place_caret(t, (1000.0, cd.y + 1.0)));
        assert_eq!(caret_of(&mut page, "t").0.unwrap(), cd);
        assert!(page.place_caret(t, (start.x, ab.y - 500.0)));
        assert_eq!(caret_of(&mut page, "t").0.unwrap(), start);
        assert!(page.place_caret(t, (start.x, cd.y + 1.0)));
        assert!(page.insert_text(t, "X"));
        assert_eq!(starfish_layout::textarea_value(&page.doc, t), "ab\nXcd");
        assert!(page.place_caret(t, (1000.0, cd.y + 500.0)));
        assert_eq!(caret_of(&mut page, "t").0.unwrap().y, cd.y);
    }

    #[test]
    fn caret_offset_belongs_to_one_control() {
        let mut page = load_e82("<input id='a' value='abc'><input id='b' value='xyz'>");
        let (a, b) = (page.fragment_target("a").unwrap(), page.fragment_target("b").unwrap());
        assert!(!page.move_caret(a, CaretMove::Home), "it is there");
        assert!(page.move_caret(b, CaretMove::End));
        let end = caret_x_after("<input id='a' value='abc'><input id='i' value='xyz'>", "");
        assert_eq!(cx(&mut page, "b"), end);
        assert!(page.insert_text(b, "!"));
        assert_eq!(value(&page, "b"), "xyz!");
        // E101-M3: the first control keeps its own caret (it used to be
        // forgotten: the selection is per control now, as scripts see it).
        assert!(page.insert_text(a, "d"));
        assert_eq!(value(&page, "a"), "dabc");
    }

    #[test]
    fn caret_offset_does_not_change_the_pixels() {
        let mut page = load_e82("<input id='i' value='abc'>");
        let i = page.fragment_target("i").unwrap();
        let (idle, _) = page.render(200.0, 0.0);
        caret_of(&mut page, "i");
        assert!(page.move_caret(i, CaretMove::Right) && page.place_caret(i, (0.0, 0.0)));
        assert_eq!(idle.data(), page.render(200.0, 0.0).0.data());
    }
}

#[cfg(test)]
mod e90_tests {
    use super::*;
    use std::cell::RefCell;

    /// Logs every `prefetch` call (its URLs, space-separated) and `fetch`;
    /// every fetch fails, so the page renders with defaults.
    #[derive(Default)]
    struct Log(RefCell<Vec<String>>);

    impl ResourceLoader for Log {
        fn fetch(&self, url: &Url) -> Result<starfish_net::Resource, LoadError> {
            self.0.borrow_mut().push(format!("fetch {url}"));
            Err(LoadError::NotFound(url.clone()))
        }
        fn prefetch(&self, urls: &[Url]) {
            let urls: Vec<&str> = urls.iter().map(Url::as_str).collect();
            self.0
                .borrow_mut()
                .push(format!("prefetch {}", urls.join(" ")));
        }
    }

    fn doc_url() -> Url {
        Url::parse("http://site.test/dir/page.html").unwrap()
    }

    #[cfg(feature = "web-fonts")] // E104-M5
    #[test]
    fn load_prefetches_sheets_scripts_images_then_fonts_and_backgrounds() {
        let html = r#"<link rel=stylesheet href="s.css"><script src="x.js"></script>
            <script type=module src="m.js"></script>
            <style>@font-face { font-family: f; src: url(f.woff2) format("woff2"),
              url(f.ttf) format("truetype") } p { font-family: f }</style><p>x</p>
            <img src="i.png"><div style="background-image:url(bg.png);height:5px"></div>"#;
        let log = Log::default();
        Page::load(html, &doc_url(), 200.0, &log, MediaPrefs::default()).render(200.0, 0.0);
        let log = log.0.into_inner();
        let d = "http://site.test/dir";
        assert_eq!(log[0], format!("prefetch {d}/s.css {d}/x.js {d}/i.png"));
        assert!(log.contains(&format!("prefetch {d}/f.woff2")), "{log:#?}");
        assert!(log.contains(&format!("prefetch {d}/f.ttf")), "{log:#?}");
        let bg = log
            .iter()
            .position(|e| e.starts_with("prefetch") && e.contains("bg.png"));
        let fetch_bg = log.iter().position(|e| *e == format!("fetch {d}/bg.png"));
        assert!(bg.is_some() && bg < fetch_bg, "{log:#?}");
    }

    #[cfg(feature = "js")] // E104-M5
    #[test]
    fn base_href_moves_resources_and_links_not_location() {
        let html = r#"<base href="/assets/"><base href="http://ignored.test/">
            <link rel=stylesheet href="s.css"><img src="i.png">
            <a href="next.html">next</a><script src="x.js"></script>
            <script>document.body.setAttribute("data-u", location.href)</script>"#;
        let log = Log::default();
        let page = Page::load(html, &doc_url(), 200.0, &log, MediaPrefs::default());
        let (_, info) = page.render(200.0, 0.0);
        let log = log.0.borrow();
        assert!(
            log.contains(&"fetch http://site.test/assets/s.css".into()),
            "{log:#?}"
        );
        assert!(
            log.contains(&"fetch http://site.test/assets/i.png".into()),
            "{log:#?}"
        );
        // E91-M7: the script prefetch and the script fetch agree on the base.
        let a = "http://site.test/assets";
        assert_eq!(log[0], format!("prefetch {a}/s.css {a}/i.png {a}/x.js"));
        assert!(log.contains(&format!("fetch {a}/x.js")), "{log:#?}");
        assert_eq!(
            info.links[0].1.as_str(),
            "http://site.test/assets/next.html"
        );
        let body = subtree(&page.doc, page.doc.root())
            .into_iter()
            .find(|&n| page.doc.tag_name(n) == Some("body"))
            .unwrap();
        assert_eq!(
            page.doc.get_attribute(body, "data-u"),
            Some(doc_url().as_str())
        );
    }

    #[test]
    fn no_base_href_resolves_against_the_document() {
        let log = Log::default();
        let page = Page::load(
            r#"<a href="next.html">n</a>"#,
            &doc_url(),
            200.0,
            &log,
            MediaPrefs::default(),
        );
        assert_eq!(
            page.render(200.0, 0.0).1.links[0].1.as_str(),
            "http://site.test/dir/next.html"
        );
    }

    #[test]
    fn svg_background_image_paints() {
        // E90-M8: `background-image: url(x.svg)` paints the SVG (HN's vote arrows).
        let dir = std::env::temp_dir().join(format!("e90-svg-bg-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("t.svg"),
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 4 4"><rect width="4" height="4" fill="red"/></svg>"#,
        )
        .unwrap();
        let html = "<body style=margin:0><div style='width:20px;height:20px;\
            background-image:url(t.svg);background-repeat:no-repeat;background-size:10px'></div>";
        let base = starfish_net::file_url_from_path(&dir.join("p.html")).unwrap();
        let pm = render_document(html, &base, 50.0, &starfish_net::RouterLoader::new());
        let _ = std::fs::remove_dir_all(&dir);
        let at = |x, y| {
            let c = pm.pixel(x, y).unwrap();
            (c.red(), c.green(), c.blue())
        };
        assert_eq!(at(5, 5), (255, 0, 0), "tile scaled to 10px");
        assert_eq!(at(15, 15), (255, 255, 255), "no-repeat");
    }

    #[test]
    fn block_effects_apply_once_to_its_text() {
        // E90-M8: line / text boxes borrow their block's style ref; the block's
        // transform and opacity were applied again per box (text moved 3×, faded
        // to 1/8).
        let html = "<body style='margin:0;font-size:40px'>\
            <div style='transform:translateX(100px)'>I</div><div style='opacity:0.5'>W</div>";
        let pm = render_document(html, &doc_url(), 300.0, &starfish_net::RouterLoader::new());
        let band = |y0: u32, y1: u32| {
            let mut ink = Vec::new();
            for y in y0..y1 {
                for x in 0..300 {
                    let r = pm.pixel(x, y).unwrap().red();
                    if r < 250 {
                        ink.push((r, x));
                    }
                }
            }
            ink
        };
        let moved = band(0, 40);
        let left = moved.iter().map(|&(_, x)| x).min().unwrap();
        assert!(
            (100..120).contains(&left),
            "translated once: ink starts at {left}"
        );
        let darkest = band(48, 90).iter().map(|&(r, _)| r).min().unwrap();
        assert!(
            (110..150).contains(&darkest),
            "opacity once: darkest {darkest}"
        );
    }
}

#[cfg(test)]
mod e92_tests {
    use super::*;

    const PAGE: &str = "<html><head><style>#b{width:50px;height:50px;background:blue}\
        #b:hover{background:red}</style></head><body><div id='b'></div><p id='c'>c</p>\
        <input id='i' value='ab'><div id='s' onclick=\"this.textContent='changed'\">s</div>\
        </body></html>";

    fn live() -> Page<'static> {
        let base = Url::parse("http://example.com/").unwrap();
        Page::load_live(
            PAGE,
            &base,
            200.0,
            std::rc::Rc::new(LocalLoader),
            MediaPrefs::default(),
        )
    }

    /// Render as the shell does: (pixels, info, whether layout + paint ran); a
    /// reuse gives back the previous frame (`last`).
    fn frame(page: &Page, last: &mut Option<(Vec<u8>, PageInfo)>) -> (Vec<u8>, PageInfo, bool) {
        let ran = match page.render_changed(200.0, 0.0) {
            Some((pm, info)) => {
                *last = Some((pm.data().to_vec(), info));
                true
            }
            None => false,
        };
        let (px, info) = last.clone().expect("a first frame");
        (px, info, ran)
    }

    fn hover(page: &mut Page, id: &str) {
        let n = page.fragment_target(id);
        page.set_interaction(Interaction {
            hover: n,
            ..Default::default()
        });
    }

    #[test]
    fn hover_without_a_matching_rule_reuses_the_frame() {
        let mut page = live();
        let mut last = None;
        let (idle, _, ran) = frame(&page, &mut last);
        assert!(ran);
        assert!(!frame(&page, &mut last).2, "same state → reused");
        hover(&mut page, "c");
        let (hovered, _, ran) = frame(&page, &mut last);
        assert!(!ran, "no :hover rule matches #c");
        assert_eq!(idle, hovered);
        // Another width is another layout.
        page.render(150.0, 0.0);
        assert_eq!(page.full_renders.get(), 2);
    }

    #[test]
    fn hover_that_restyles_matches_a_fresh_render() {
        let mut page = live();
        let mut last = None;
        let (idle, _, _) = frame(&page, &mut last);
        hover(&mut page, "b");
        let (hovered, _, ran) = frame(&page, &mut last);
        assert!(ran && hovered != idle);
        let mut fresh = live();
        hover(&mut fresh, "b");
        assert_eq!(hovered, frame(&fresh, &mut None).0);
        // Back to idle: restyled again, the first frame's pixels.
        hover(&mut page, "none");
        let (back, _, ran) = frame(&page, &mut last);
        assert!(ran && back == idle);
    }

    #[cfg(feature = "js")] // E104-M5
    #[test]
    fn script_dom_change_re_renders() {
        let mut page = live();
        let mut last = None;
        let (idle, _, _) = frame(&page, &mut last);
        let s = page.fragment_target("s").unwrap();
        assert_eq!(page.dispatch_event(s, "click"), (false, true));
        let (changed, _, ran) = frame(&page, &mut last);
        assert!(ran && changed != idle);
    }

    #[test]
    fn value_caret_and_focus_changes_re_render() {
        let mut page = live();
        let mut last = None;
        let i = page.fragment_target("i").unwrap();
        page.set_interaction(Interaction {
            focus: Some(i),
            ..Default::default()
        });
        let (_, focused, ran) = frame(&page, &mut last);
        assert!(ran && focused.caret.is_some());
        assert!(page.move_caret(i, CaretMove::Right));
        let (_, moved, ran) = frame(&page, &mut last);
        assert!(ran, "caret moved");
        assert!(moved.caret.unwrap().x > focused.caret.unwrap().x);
        assert!(page.insert_text(i, "X"));
        assert!(frame(&page, &mut last).2, "value changed");
        assert!(!frame(&page, &mut last).2);
        // Focus leaving the control drops its caret.
        page.set_interaction(Interaction::default());
        let (_, blurred, ran) = frame(&page, &mut last);
        assert!(ran && blurred.caret.is_none());
    }
}

#[cfg(test)]
#[cfg_attr(not(feature = "js"), allow(dead_code, unused_imports))] // E104-M5: helpers of the gated tests
mod e94_tests {
    use super::*;

    /// `#t` transitions its width from the pre-script style (10px) to the
    /// scripted `.wide` one (110px); a click injects a sheet that moves the
    /// pre-script width to 50px.
    const PAGE: &str = "<html><head><style>#t{height:10px;background:blue;width:10px;\
        transition:width 1s linear} #t.wide{width:110px}</style></head><body>\
        <div id='t'></div><div id='s' onclick=\"var e=document.createElement('style');\
        e.textContent='#t{width:50px}';document.head.appendChild(e)\">s</div>\
        <script>t.offsetWidth;document.getElementById('t').className='wide'</script></body></html>";

    fn live(html: &str) -> Page<'static> {
        let base = Url::parse("http://example.com/").unwrap();
        Page::load_live(
            html,
            &base,
            200.0,
            std::rc::Rc::new(LocalLoader),
            MediaPrefs::default(),
        )
    }

    fn px(page: &Page) -> Vec<u8> {
        page.render(200.0, 0.5).0.data().to_vec()
    }

    // E94-M5: replaced sheets restyle the page under a transition.
    #[cfg(feature = "js")] // E104-M5
    #[test]
    fn replaced_sheets_restyle_the_transition_start() {
        let mut page = live(PAGE);
        let before = px(&page);
        assert_eq!(before, px(&page), "cached start styles render the same");
        let s = page.fragment_target("s").unwrap();
        assert_eq!(page.dispatch_event(s, "click"), (false, true));
        let after = px(&page);
        // E139-M2: the transition runs from where it started.
        assert_eq!(before, after, "the sheet does not change where it goes");
        // In a page that had both sheets it starts somewhere else.
        let both = PAGE.replace(
            "</style></head>",
            "</style><style>#t{width:50px}</style></head>",
        );
        assert_ne!(after, px(&live(&both)));
    }
}

#[cfg(test)]
mod e95_tests {
    use super::*;

    const BODY: &str = "<body><div class='a' id='a1'><p class='b'>x <span class='c'>y</span></p>\
        <div class='c'><span class='b'>z</span> <i>w</i></div></div>\
        <p class='b'>n</p><p class='d'>m <span>k</span></p>\
        <ul><li>one</li><li class='a'>two</li></ul>\
        <div id='t' style='width:40px;height:20px;background:gray'></div></body>";

    const CSS: &str = "p, div { margin: 4px }
        .a:hover { color: red }
        .a:hover .b { background-color: blue }
        .a:hover > .c { font-size: 30px; padding-left: 1em }
        .a:hover + .b { color: green; transform: translateX(10px) }
        .a:hover ~ .d { border-top: 2px solid red }
        .a:hover::before { content: 'x'; color: purple }
        .b:hover::after { content: 'y' }
        #t { transition: background-color 1s } #t:hover { background-color: red }";

    fn page(css: &str) -> Page<'static> {
        let html = format!("<html><head><style>{css}</style></head>{BODY}</html>");
        let base = Url::parse("http://example.com/").unwrap();
        Page::load(&html, &base, 300.0, LocalLoader, MediaPrefs::default())
    }

    /// Hover every hit box in turn: each `render_changed` frame (or the
    /// frame it keeps) equals a full render. Returns `render_changed`'s
    /// layout + paint count.
    fn hover_all(css: &str, at: f32) -> usize {
        let (mut inc, mut full) = (page(css), page(css));
        let (mut shown, info) = inc.render(300.0, at);
        let before = inc.full_renders.get();
        let mut hovers: Vec<Option<NodeId>> = info.hit.iter().map(|h| Some(h.1)).collect();
        hovers.push(None);
        for hover in hovers {
            let i = Interaction {
                hover,
                ..Default::default()
            };
            inc.set_interaction(i);
            full.set_interaction(i);
            if let Some((p, _)) = inc.render_changed(300.0, at) {
                shown = p;
            }
            assert_eq!(shown.data(), full.render(300.0, at).0.data(), "{hover:?}");
        }
        inc.full_renders.get() - before
    }

    #[test]
    fn incremental_hover_frames_equal_full_renders() {
        let renders = hover_all(CSS, 0.0);
        assert!(renders > 0);
        hover_all(CSS, 0.5);
    }

    #[test]
    fn hover_inside_has_falls_back_and_still_equals() {
        hover_all(
            &format!("{CSS} div:has(span:hover) {{ outline: 2px solid red }}"),
            0.0,
        );
    }
}

#[cfg(test)]
mod e96_tests {
    use super::*;

    /// A tall page (over tiny-skia's 8191-row tiling limit) of things that
    /// reach past their box or are painted apart: fixed / sticky boxes,
    /// opacity / filter / clip / transform layers, blurred shadows and text
    /// shadows, gradients, rounded boxes, SVG, long boxes at fractional y.
    const PAGE: &str = "<html><head><style>
        body { margin: 0; background: #eef }
        .fixed { position: fixed; top: 0; left: 0; width: 200px; height: 30px;
                 background: navy; box-shadow: 0 10px 25px red }
        .sticky { position: sticky; top: 10px; height: 20px; background: olive }
        .op { opacity: .5; height: 250px; background: green; color: white }
        .sh { margin: 40px; height: 120px; background: white;
              box-shadow: 0 0 40px 10px rgba(0,0,0,.8), inset 0 0 12px blue }
        .bl { filter: blur(6px); height: 100px; background: orange }
        .tf { transform: rotate(7deg) scale(1.2); height: 150px; background: teal }
        .cl { overflow: hidden; height: 80px; border-radius: 20px }
        .cl div { height: 300px; background: linear-gradient(red, blue) }
        .ts { font-size: 40px; text-shadow: 3px 9px 8px purple }
        .rr { height: 90px; border-radius: 30px; border: 5px solid black;
              background: radial-gradient(yellow, maroon) }
    </style></head><body>
        <div class='fixed' id='fixed'></div>
        <p>top text</p><div class='sticky' id='sticky'>sticky</div>
        <div class='op' id='op'>half <b>opaque</b> text in a layer</div>
        <div class='sh' id='sh'>shadowed</div>
        <div class='bl' id='bl'>blurred</div>
        <p class='ts' id='ts'>Shadowed words</p>
        <div class='tf' id='tf'>turned</div>
        <div class='cl' id='cl'><div></div></div>
        <div class='rr' id='rr'></div>
        <svg id='svg' width='120' height='120'><circle cx='60' cy='60' r='50' fill='red'
             stroke='black' stroke-width='8'/></svg>
        <div style='height:600px; background: linear-gradient(white, gray)'></div>
        <div id='long' style='height:7000.3px; margin-top:.4px; background:#abc'>long</div>
        <p>bottom text</p>
    </body></html>";

    fn page() -> Page<'static> {
        let base = Url::parse("http://example.com/").unwrap();
        Page::load(PAGE, &base, 300.0, LocalLoader, MediaPrefs::default())
    }

    /// The bytes of pixel rows `top..bottom` (clamped) of `p`.
    fn rows(p: &Pixmap, top: u32, bottom: u32) -> &[u8] {
        let (w, h) = (p.width() as usize * 4, p.height());
        &p.data()[top.min(h) as usize * w..bottom.min(h) as usize * w]
    }

    /// Rows `top..bottom` of a render / raster of them equal the full render's.
    fn check(full: &Pixmap, banded: &Pixmap, top: u32, bottom: u32) {
        assert_eq!(
            (banded.width(), banded.height()),
            (full.width(), full.height())
        );
        assert!(
            rows(banded, top, bottom) == rows(full, top, bottom),
            "{top}..{bottom}"
        );
    }

    #[test]
    fn rasterised_rows_equal_the_full_render() {
        let (full, info) = page().render(300.0, 0.0);
        let h = full.height();
        assert!(h > 8191, "{h}");
        let banded = page();
        for (top, bottom) in [(0, 200), (650, 1100)] {
            check(
                &full,
                &banded.render_rows(300.0, 0.0, Some(top..bottom)).0,
                top,
                bottom,
            );
        }
        // Band edges just past each box (where only its reach — shadow,
        // blur, transform — gets in) and through it, plus the page end.
        let mut bands = vec![(h - 250, h + 50), (5000, 5800), (8100, 8300)];
        for id in [
            "fixed", "sticky", "op", "sh", "bl", "ts", "tf", "cl", "rr", "svg", "long",
        ] {
            let n = banded.fragment_target(id).unwrap();
            let r = info.hit.iter().find(|b| b.1 == n).unwrap().0;
            let (top, bottom) = (r.y.max(0.0) as u32, (r.y + r.height) as u32);
            bands.extend([
                (bottom + 3, bottom + 120),
                (top.saturating_sub(120), top.saturating_sub(3)),
            ]);
            bands.extend([((top + bottom) / 2, bottom + 40), (top + 1, top + 90)]);
        }
        let mut culled = false;
        for (top, bottom) in bands {
            let r = banded.raster_rows(top..bottom).unwrap();
            check(&full, &r, top, bottom);
            // Rows far from the band are not painted.
            culled |= rows(&r, bottom + 300, bottom + 301).iter().all(|&b| b == 0);
        }
        assert!(culled);
        // All rows: the full render.
        let all = banded.raster_rows(0..u32::MAX).unwrap();
        assert_eq!(all.data(), full.data());
    }
}

#[cfg(test)]
mod e107_tests {
    use super::*;
    use starfish_net::{file_url_from_path, LocalLoader};

    // E107-M1: imported sheets come before the importing sheet, resolved
    // against the importing sheet's URL, recursively; a missing one is skipped.
    #[test]
    fn imports_cascade_before_their_sheet() {
        let dir = std::env::temp_dir().join(format!("starfish-e107m1-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("css")).unwrap();
        std::fs::write(dir.join("css/a.css"), "a { color: red }").unwrap();
        std::fs::write(dir.join("css/b.css"), "b { color: red }").unwrap();
        let url = file_url_from_path(&dir.join("css/main.css")).unwrap();
        let sheet_with = |css: &str, imports: &[&str]| {
            let mut s = starfish_css::parse_stylesheet(css);
            let import = |url: &&str| starfish_css::Import {
                url: url.to_string(),
                gates: Vec::new(),
                layer: None,
                scope: None,
                layers: 0,
            };
            s.imports = imports.iter().map(import).collect();
            s
        };
        let mut sheets = Vec::new();
        let main = sheet_with("p { color: red }", &["a.css", "missing.css", "b.css"]);
        push_with_imports(
            &mut sheets,
            main,
            &url,
            &guarded(&Document::new(), &url, &LocalLoader, "style-src"),
            "UTF-8",
            &Csp::default(),
            0,
        );
        assert_eq!(sheets.len(), 3);
        let first = |s: &Stylesheet| format!("{:?}", s.rules[0].selectors);
        assert!(first(&sheets[0]).contains("\"a\""), "{}", first(&sheets[0]));
        assert!(first(&sheets[1]).contains("\"b\""));
        assert!(first(&sheets[2]).contains("\"p\""));
        std::fs::remove_dir_all(&dir).ok();
    }

    /// E171-M4: the imports of a sheet are asked for together: each answer waits for the
    /// other question.
    #[test]
    fn imports_load_at_once() {
        use std::io::{BufRead, BufReader, Write};
        use std::sync::{Arc, Barrier};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = Url::parse(&format!("http://{}/m.css", listener.local_addr().unwrap())).unwrap();
        let both = Arc::new(Barrier::new(2));
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let both = both.clone();
                std::thread::spawn(move || {
                    let lines = BufReader::new(&stream).lines().map_while(Result::ok);
                    lines.take_while(|l| !l.is_empty()).for_each(drop);
                    both.wait();
                    let _ = write!(&stream, "HTTP/1.1 200 OK\r\nContent-Type: text/css\r\nContent-Length: 4\r\nConnection: close\r\n\r\np {{}}");
                });
            }
        });
        let router = RouterLoader::with_timeout(std::time::Duration::from_secs(5));
        let loader = CachingLoader::new(router);
        let main = starfish_css::parse_stylesheet("@import 'a.css'; @import 'b.css';");
        let mut sheets = Vec::new();
        let guard = guarded(&Document::new(), &url, &loader, "style-src");
        push_with_imports(&mut sheets, main, &url, &guard, "UTF-8", &Csp::default(), 0);
        assert_eq!(sheets.len(), 3);
    }
}

#[cfg(test)]
mod e114_tests {
    use super::*;
    use starfish_net::LocalLoader;

    // E114-M5: a click on a checkbox clears its `indeterminate`.
    #[test]
    fn a_click_settles_an_indeterminate_checkbox() {
        let base = Url::parse("file:///t.html").unwrap();
        let html = "<input type=checkbox id=c>";
        let mut page = Page::load(html, &base, 100.0, &LocalLoader, MediaPrefs::default());
        let c = page.fragment_target("c").unwrap();
        page.doc.set_indeterminate(c, true);
        assert!(page.activate(c));
        assert!(page.doc.checkedness(c) && !page.doc.indeterminate(c));
    }

    // E114-M4: a sign goes only at the start (`-`) or after `e`, and never
    // next to another sign.
    #[test]
    fn number_typing_keeps_one_sign_per_place() {
        assert_eq!(number_signs("1e+1", 2, 2, "-"), "");
        assert_eq!(number_signs("1e+1", 2, 2, "+"), "");
        assert_eq!(number_signs("1e+1", 0, 0, "+"), "");
        assert_eq!(number_signs("1e+1", 0, 0, "-"), "-");
        assert_eq!(number_signs("1e", 2, 2, "+-5"), "+5");
        assert_eq!(number_signs("12", 1, 1, "-3"), "3");
        assert_eq!(number_signs("", 0, 0, "-1e-2"), "-1e-2");
    }

    // E114-M4: a radio group is one Tab stop — its checked focusable radio,
    // else its first focusable one; the focused radio stays in the order.
    #[test]
    fn a_radio_group_is_one_tab_stop() {
        let base = Url::parse("file:///t.html").unwrap();
        let html = "<input id=s><input type=radio name=r id=a><input type=radio name=r id=b>\
                    <input type=radio name=r id=c><button id=e>e</button>";
        let mut page = Page::load(html, &base, 100.0, &LocalLoader, MediaPrefs::default());
        let id = |p: &Page, s| p.fragment_target(s).unwrap();
        let (s, a, b, e) = (
            id(&page, "s"),
            id(&page, "a"),
            id(&page, "b"),
            id(&page, "e"),
        );
        assert_eq!(page.next_focusable(Some(s), false), Some(a));
        assert_eq!(page.next_focusable(Some(e), true), Some(a));
        assert_eq!(page.next_focusable(Some(a), false), Some(e));
        page.mutate(|d| d.set_checkedness(b, true));
        assert_eq!(page.next_focusable(Some(s), false), Some(b));
        assert_eq!(page.next_focusable(Some(a), false), Some(b));
        assert_eq!(page.next_focusable(Some(b), true), Some(s));
        // A disabled checked radio leaves the stop to the first enabled one.
        page.mutate(|d| d.set_attribute(b, "disabled", ""));
        assert_eq!(page.next_focusable(Some(s), false), Some(a));
    }

    // E114-M4: `maxlength` does not cut what is typed into a number.
    #[test]
    fn maxlength_does_not_apply_to_numbers() {
        let base = Url::parse("file:///t.html").unwrap();
        let html = "<input type=number maxlength=1 id=n><input maxlength=1 id=t>";
        let mut page = Page::load(html, &base, 100.0, &LocalLoader, MediaPrefs::default());
        let (n, t) = (
            page.fragment_target("n").unwrap(),
            page.fragment_target("t").unwrap(),
        );
        assert!(page.insert_text(n, "1234"));
        assert!(page.insert_text(t, "1234"));
        assert_eq!(page.document().control_value(n), "1234");
        assert_eq!(page.document().control_value(t), "1");
    }
}

#[cfg(test)]
mod e117_tests {
    use super::*;
    use starfish_net::LocalLoader;

    // E117-M3: `animVal` and `getComputedStyle` see what SMIL animates at
    // the document time; an animation to a value the attribute cannot take
    // has no effect.
    #[cfg(feature = "js")]
    #[test]
    fn scripts_see_smil_animated_values() {
        let base = Url::parse("file:///t.html").unwrap();
        let html = "<svg id=s><rect id=r x=10 width=5 height=5 fill=red>\
                    <animate attributeName=x from=0 to=100 dur=10s />\
                    <animate attributeName=width from='1 px' to='3 px' dur=10s />\
                    <animate attributeName=fill from=#000 to=#00f dur=10s /></rect></svg>\
                    <script>s.pauseAnimations(); s.setCurrentTime(5);\
                    document.title = [r.x.animVal.value, r.x.baseVal.value, r.width.animVal.value,\
                    getComputedStyle(r).fill].join();</script>";
        let page = Page::load(html, &base, 100.0, &LocalLoader, MediaPrefs::default());
        assert_eq!(document_title(&page.doc).as_deref(), Some("50,10,5,rgb(0, 0, 128)"));
    }

    // E117-M4: shapes measure, matrices compose up to the viewport, and an
    // animation element reports its interval and sends its events.
    #[cfg(feature = "js")]
    #[test]
    fn svg_geometry_timing_and_events() {
        let base = Url::parse("file:///t.html").unwrap();
        let html = "<body style='margin:0'><svg id=s width=200 height=100 viewBox='0 0 100 50'>\
                    <g transform='translate(10 5)'><rect id=r x=1 y=2 width=10 height=20 transform='scale(2)'/>\
                    <path id=p d='M0 0 C 0 10 10 10 10 0'/></g>\
                    <animate id=a attributeName=x begin=indefinite dur=2s /></svg><script>\
                    const b = p.getBBox(), m = r.getCTM(), out = [b.y, b.height, m.a, m.e, m.f,\
                    r.getScreenCTM().e, Math.round(p.getTotalLength())];\
                    a.addEventListener('endEvent', () => { out.push('end', s.getCurrentTime());\
                    document.title = out.join(); });\
                    a.beginElementAt(1); out.push(a.getStartTime(), a.getSimpleDuration());</script>";
        let page = Page::load(html, &base, 300.0, &LocalLoader, MediaPrefs::default());
        assert_eq!(
            document_title(&page.doc).as_deref(),
            Some("0,7.5,4,20,10,20,20,1,2,end,3")
        );
    }

    // E117-M4: an SVG document (`.svg`) is parsed as XML and its `<svg>`
    // painted as SVG.
    #[test]
    fn an_svg_document_paints_its_svg() {
        let base = Url::parse("file:///t.svg").unwrap();
        let svg = "<svg xmlns='http://www.w3.org/2000/svg'><title>T</title>\
                   <rect width='20' height='20' fill='#008000'/></svg>";
        let page = Page::load(svg, &base, 100.0, &LocalLoader, MediaPrefs::default());
        let root = page
            .doc
            .children(page.doc.root())
            .into_iter()
            .find(|&n| page.doc.tag_name(n).is_some());
        assert_eq!(root.and_then(|n| page.doc.tag_name(n)), Some("svg"));
        let (pm, _) = page.render(100.0, 0.0);
        let p = pm.pixel(10, 10).unwrap();
        assert_eq!((p.red(), p.green(), p.blue()), (0, 128, 0));
    }
}
