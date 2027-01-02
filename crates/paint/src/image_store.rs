//! Image loading + cache (E3-M1 §6). Resolves `<img src>` as a URL against the
//! document base and fetches the bytes through a `ResourceLoader`, decoding
//! PNG/JPEG to RGBA8 once per resolved URL; both layout (intrinsic size) and
//! paint (pixels) read from the same store. Never panics — a missing or
//! undecodable image is cached as `None` (a broken image).

use std::collections::HashMap;

use image::ImageDecoder;
use starfish_style::BgImage;
use starfish_net::{ResourceLoader, Url};

/// One decoded image: tightly-packed RGBA8, row-major, `width*height*4` bytes.
#[derive(Clone)]
pub struct DecodedImage {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    /// E108-M9: see `half`.
    half: std::cell::OnceCell<Box<DecodedImage>>,
}

impl DecodedImage {
    pub fn new(width: u32, height: u32, rgba: Vec<u8>) -> DecodedImage {
        DecodedImage { width, height, rgba, half: Default::default() }
    }

    /// The image at half its size, made once: drawing a large one much smaller
    /// from a few of its pixels would be jagged.
    pub(crate) fn half(&self) -> &DecodedImage {
        self.half.get_or_init(|| {
            let (w, h) = ((self.width / 2).max(1), (self.height / 2).max(1));
            let mut rgba = Vec::with_capacity((w * h * 4) as usize);
            for y in 0..h {
                let rows = y * self.height / h..(y + 1) * self.height / h;
                for x in 0..w {
                    let (mut sum, mut n) = ([0u32; 4], 0);
                    for at in rows.clone().flat_map(|r| {
                        (x * self.width / w..(x + 1) * self.width / w).map(move |c| r * self.width + c)
                    }) {
                        let p = &self.rgba[at as usize * 4..][..4];
                        (0..3).for_each(|i| sum[i] += p[i] as u32 * p[3] as u32);
                        sum[3] += p[3] as u32;
                        n += 1;
                    }
                    let a = sum[3].max(1);
                    rgba.extend([sum[0] / a, sum[1] / a, sum[2] / a, sum[3] / n].map(|v| v as u8));
                }
            }
            Box::new(DecodedImage::new(w, h, rgba))
        })
    }
}

/// A parsed SVG file referenced by `<img src=*.svg>` (E15-M3): its own DOM, the
/// `<svg>` root within it, and its intrinsic content size. The paint pass drives
/// the existing inline-SVG painter over `doc`/`svg_id` into the `<img>` box.
pub struct ParsedSvg {
    pub doc: starfish_dom::Document,
    pub svg_id: starfish_dom::NodeId,
    /// E137-M1: the styles of its own `<style>`s; empty without one.
    pub styled: starfish_style::StyledTree,
    pub intrinsic: (f32, f32),
    /// E108-M9: what it says of its size (backgrounds have no default one).
    pub natural: starfish_layout::NaturalSize,
}

/// E104-M3: how many bytes of decoded pixels a page keeps beyond those its
/// current frame shows (`ImageStore::evict`).
// shortcut: a constant; make it a setting of the embedder when one runs on a
// device where 32 MB is too much.
pub(crate) const IMAGE_CACHE_BYTES: usize = 32 << 20;

/// An image and the pass that last asked for it (E104-M3).
struct Entry {
    image: Option<DecodedImage>,
    used: u64,
    /// Can come back through `get`: not a child frame's pixels, and not a
    /// `blob:` URL, which a script may have revoked.
    again: bool,
}

/// The decoded images of one document, keyed by **resolved URL**: a retained
/// `Page` moves it into each render's `ImageStore` and takes it back afterwards,
/// so later renders neither re-fetch nor re-decode (E77-M4).
#[derive(Default)]
pub(crate) struct ImageCache {
    raster: HashMap<Url, Entry>,
    svgs: HashMap<Url, Option<ParsedSvg>>,
    pass: u64,
}

/// E104-M2: the decoded pixels and the parsed SVG documents.
// Leaves out: the URL keys and the entries of failed loads.
impl crate::MemoryReport for ImageCache {
    fn bytes(&self) -> Vec<(&'static str, usize)> {
        let total = |doc: &starfish_dom::Document| doc.bytes().iter().map(|e| e.1).sum::<usize>();
        vec![
            ("decoded", self.raster.values().flat_map(|e| &e.image).map(|i| i.rgba.capacity()).sum()),
            ("svg documents", self.svgs.values().flatten().map(|s| total(&s.doc)).sum()),
        ]
    }
}

/// Cache of decoded images keyed by **resolved URL**. Each `src` is decoded at
/// most once; both layout (intrinsic size) and paint (pixels) read from here. A
/// failed resolve / fetch / decode is cached as `None` so we don't retry.
pub struct ImageStore<'a> {
    base: Url,
    loader: &'a dyn ResourceLoader,
    cache: HashMap<Url, Entry>,
    /// E15-M3: parsed `<img src=*.svg>` files, keyed by resolved URL (the raster
    /// `cache` never gets an entry for these — they render via the SVG painter).
    svgs: HashMap<Url, Option<ParsedSvg>>,
    /// E104-M3: counts the calls of `next_pass`.
    pass: u64,
}

impl<'a> ImageStore<'a> {
    /// Create a store resolving relative `src` against `base` (the document's
    /// URL) and fetching through `loader`.
    pub fn new(base: Url, loader: &'a dyn ResourceLoader) -> ImageStore<'a> {
        ImageStore::with_cache(base, loader, ImageCache::default())
    }

    /// Like `new`, but starting from the images an earlier store decoded.
    pub(crate) fn with_cache(
        base: Url,
        loader: &'a dyn ResourceLoader,
        cache: ImageCache,
    ) -> ImageStore<'a> {
        ImageStore {
            base,
            loader,
            cache: cache.raster,
            svgs: cache.svgs,
            pass: cache.pass,
        }
    }

    /// Give the decoded images back, to seed the next store.
    pub(crate) fn into_cache(self) -> ImageCache {
        ImageCache {
            raster: self.cache,
            svgs: self.svgs,
            pass: self.pass,
        }
    }

    /// Resolve a raw `src` attribute to the absolute `Url` we key on. `None` for
    /// an unresolvable reference (cached as a broken image by the caller).
    pub(crate) fn resolve(&self, src: &str) -> Option<Url> {
        // E215-M6: the same pixels at any density (that of a `srcset` can go with the window).
        let Some((file, rest)) = src.split_once(starfish_style::DENSITY) else {
            return self.base.join(src).ok();
        };
        let marks = rest.find('#').map_or("", |i| &rest[i..]);
        self.base.join(&format!("{file}{marks}")).ok()
    }

    /// E108-M9: the file of an image, and if it is drawn as it is stored. (Not one
    /// of another origin: the page could tell its orientation.)
    fn file_of(&self, key: &Url) -> (Url, bool) {
        match key.as_str().strip_suffix(starfish_style::AS_STORED).map(Url::parse) {
            Some(Ok(url)) => {
                let same = url.origin() == self.base.origin() || matches!(url.scheme(), "file" | "data" | "blob");
                (url, same)
            }
            _ => (key.clone(), false),
        }
    }

    /// E90-M7: hand the not-yet-decoded `srcs` to the loader's `prefetch`, so
    /// the `get`s that follow find their bytes already fetched.
    pub(crate) fn prefetch(&self, srcs: &[String]) {
        let new = |u: &Url| !self.cache.contains_key(u) && !self.svgs.contains_key(u);
        let urls: Vec<Url> = srcs
            .iter()
            .filter_map(|s| self.resolve(s))
            .filter(new)
            .map(|u| self.file_of(&u).0)
            .collect();
        self.loader.prefetch(&urls);
    }

    /// Load + decode (or fetch from cache) the image at `src`. Returns `None`
    /// for an unresolvable / missing / undecodable image (cached so repeats are
    /// cheap). Never panics.
    pub fn get(&mut self, src: &str) -> Option<&DecodedImage> {
        let key = self.resolve(src)?;
        // E15-M3: SVG references parse into the SVG cache, never the raster
        // cache (`image::load_from_memory` can't decode SVG). They render via the
        // SVG painter, so `get`/`peek` return `None` for the raster path.
        if self.svgs.contains_key(&key) {
            return None;
        }
        if !self.cache.contains_key(&key) {
            // E92-M5: fetch once; the URL, else the response's type / leading
            // bytes, decide which cache the result is filed in.
            let (url, as_stored) = self.file_of(&key);
            let res = self.loader.fetch(&url).ok(); // error → broken image
            if is_svg_url(&key) || res.as_ref().is_some_and(is_svg_resource) {
                self.svgs.insert(key, res.and_then(|r| parse_svg(&r.bytes)));
                return None;
            }
            let image = res.and_then(|r| decode(&r.bytes, !as_stored));
            let again = key.scheme() != "blob";
            self.cache.insert(key.clone(), Entry { image, used: 0, again });
        }
        let entry = self.cache.get_mut(&key)?;
        entry.used = self.pass;
        entry.image.as_ref()
    }

    /// E143-M10: decode an image a canvas has (`peek_drawn` gives it).
    #[cfg(feature = "canvas")]
    pub(crate) fn get_drawn(&mut self, image: &starfish_dom::CanvasImage) {
        let used = self.pass;
        let new = || Entry { image: decode(&image.bytes, true), used, again: true };
        self.cache.entry(drawn_key(image)).or_insert_with(new).used = used;
    }

    pub(crate) fn peek_drawn(&self, image: &starfish_dom::CanvasImage) -> Option<&DecodedImage> {
        self.cache.get(&drawn_key(image))?.image.as_ref()
    }

    /// E104-M3: what `get` hands out from here on is what the page shows now.
    pub(crate) fn next_pass(&mut self) {
        self.pass += 1;
    }

    /// E104-M3: while the images nobody asked for since `next_pass` take more
    /// than `budget` bytes, drop the one unused for longest. A later `get`
    /// fetches and decodes it again.
    // shortcut: parsed SVG documents are not counted; add them when a page is
    // found that keeps many it no longer shows.
    pub(crate) fn evict(&mut self, budget: usize) {
        let bytes = |e: &Entry| e.image.as_ref().map_or(0, |i| i.rgba.len());
        let unused = |e: &Entry| e.again && e.image.is_some() && e.used < self.pass;
        let mut old: Vec<(u64, usize, Url)> = self
            .cache
            .iter()
            .filter(|(_, e)| unused(e))
            .map(|(url, e)| (e.used, bytes(e), url.clone()))
            .collect();
        let mut held: usize = old.iter().map(|o| o.1).sum();
        old.sort();
        for (_, size, url) in old {
            if held <= budget {
                break;
            }
            self.cache.remove(&url);
            held -= size;
        }
    }

    /// E99-M2: file already-decoded pixels under `src` (a child frame's
    /// render, under its `frames::frame_key`).
    pub(crate) fn put(&mut self, src: &str, image: DecodedImage) {
        if let Some(key) = self.resolve(src) {
            let entry = Entry { image: Some(image), used: self.pass, again: false };
            self.cache.insert(key, entry);
        }
    }

    /// Read-only lookup used by paint after layout/pre-pass populated the cache.
    /// Falls back to `None` (broken image) if absent or unresolvable.
    pub fn peek(&self, src: &str) -> Option<&DecodedImage> {
        self.resolve(src)
            .and_then(|k| self.cache.get(&k))
            .and_then(|e| e.image.as_ref())
    }

    /// Read-only lookup of a parsed `<img src=*.svg>` (E15-M3), populated by the
    /// decode pre-pass via `get`. `None` if absent / unresolvable / unparsable.
    pub fn peek_svg(&self, src: &str) -> Option<&ParsedSvg> {
        self.resolve(src)
            .and_then(|k| self.svgs.get(&k))
            .and_then(|o| o.as_ref())
    }
}

impl starfish_layout::ImageSource for ImageStore<'_> {
    fn intrinsic_size(&self, src: &str) -> Option<(f32, f32)> {
        self.natural_size(src).map(|n| n.concrete())
    }

    fn natural_size(&self, src: &str) -> Option<starfish_layout::NaturalSize> {
        let raster = || self.peek(src).map(|d| starfish_layout::NaturalSize::of(d.width as f32, d.height as f32));
        let size = self.peek_svg(src).map(|p| p.natural).or_else(raster)?;
        Some(starfish_layout::at_density(src, size)) // E215-M6
    }

    fn filled_rows(
        &self,
        image: &BgImage,
        (w, h): (f32, f32),
        threshold: f32,
        m: &dyn starfish_layout::TextMeasurer,
    ) -> Option<Vec<Option<(u32, u32)>>> {
        let fonts = m.as_any()?.downcast_ref::<crate::font::FontDb>()?;
        crate::background::filled_rows(image, (w, h), threshold, fonts, self)
    }
}

/// E143-M10: no page has such a URL: the scheme is ours, and nothing is loaded.
fn drawn_key(image: &starfish_dom::CanvasImage) -> Url {
    Url::parse(&format!("starfish-canvas:{}", image.id)).expect("a valid URL")
}

/// True if `url`'s last path segment ends with `.svg` (case-insensitive), or it
/// is a `data:image/svg+xml` URL (E91-M7).
fn is_svg_url(url: &Url) -> bool {
    if url.scheme() == "data" {
        return url.path().to_ascii_lowercase().starts_with("image/svg+xml");
    }
    url.path()
        .rsplit('/')
        .next()
        .map(|seg| seg.to_ascii_lowercase().ends_with(".svg"))
        .unwrap_or(false)
}

/// E92-M5: a fetched image is SVG if served as `image/svg+xml`, or — with no
/// type or a non-image one (file://, `text/plain`, `application/octet-stream`)
/// — if its text starts with `<svg` / `<?xml` after a BOM and whitespace.
// shortcut: a leading comment / `<!DOCTYPE svg` is not sniffed; skip those
// prefixes when a page serves such an SVG untyped.
fn is_svg_resource(res: &starfish_net::Resource) -> bool {
    let ct = res.content_type.as_deref().unwrap_or("");
    let mime = ct
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    if mime == "image/svg+xml" {
        return true;
    }
    if mime.starts_with("image/") {
        return false;
    }
    let b = res
        .bytes
        .strip_prefix(b"\xEF\xBB\xBF")
        .unwrap_or(&res.bytes);
    let b = &b[b.iter().take_while(|c| c.is_ascii_whitespace()).count()..];
    b.starts_with(b"<svg") || b.starts_with(b"<?xml")
}

/// E108-M1: the size of the image at `url`, without decoding its pixels;
/// `None` if it is missing or not an image.
#[cfg(feature = "js")]
pub(crate) fn size(url: &Url, loader: &dyn ResourceLoader) -> Option<starfish_layout::NaturalSize> {
    let res = loader.fetch(url).ok()?;
    if is_svg_url(url) || is_svg_resource(&res) {
        return parse_svg(&res.bytes).map(|s| s.natural);
    }
    let mut dec = decoder(&res.bytes)?;
    let (w, h) = dec.dimensions();
    let turned = dec.orientation().is_ok_and(|o| o.to_exif() >= 5);
    let (w, h) = if turned { (h, w) } else { (w, h) };
    Some(starfish_layout::NaturalSize::of(w as f32, h as f32))
}

fn decoder(bytes: &[u8]) -> Option<impl ImageDecoder + '_> {
    let reader = image::ImageReader::new(std::io::Cursor::new(bytes));
    reader.with_guessed_format().ok()?.into_decoder().ok()
}

/// Decode fetched bytes to RGBA8, upright (E108-M9) if `turn`; `None` on any
/// decode error (never panics).
fn decode(bytes: &[u8], turn: bool) -> Option<DecodedImage> {
    let mut dec = decoder(bytes)?;
    let orientation = dec.orientation();
    let mut img = image::DynamicImage::from_decoder(dec).ok()?;
    if let (true, Ok(o)) = (turn, orientation) {
        img.apply_orientation(o);
    }
    let rgba = img.to_rgba8();
    let (width, height) = rgba.dimensions();
    Some(DecodedImage::new(width, height, rgba.into_raw()))
}

/// Parse a fetched SVG image into a `ParsedSvg` (E15-M3): parse the bytes as
/// HTML (the lenient parser keeps `<svg>` attrs+children), find the first
/// `<svg>` element, and compute its intrinsic size. `None` if the file has no
/// `<svg>` root (never panics).
pub(crate) fn parse_svg(bytes: &[u8]) -> Option<ParsedSvg> {
    let text = String::from_utf8_lossy(bytes);
    let mut doc = starfish_html::parse(&text);
    let svg_id = find_svg_root(&doc)?;
    let natural = crate::svg_viewport::natural(&doc, svg_id);
    let intrinsic = natural.concrete();
    // E91-M6: SVG-as-image with `width`+`height` but no `viewBox` scales to its
    // box as if it had `viewBox="0 0 width height"` (as browsers synthesise).
    // Pushed directly: `set_attribute` would lowercase the name to `viewbox`.
    let sized = natural.width > Some(0.0) && natural.height > Some(0.0);
    if sized && doc.get_attribute(svg_id, "viewBox").is_none() {
        if let starfish_dom::NodeKind::Element(e) = &mut doc.node_mut(svg_id).kind {
            // E108-M9: and it is stretched to a box of another ratio.
            e.attrs.retain(|a| a.name != "preserveAspectRatio");
            let view_box = format!("0 0 {} {}", intrinsic.0, intrinsic.1);
            for (name, value) in [("viewBox", view_box), ("preserveAspectRatio", "none".into())] {
                e.attrs.push(starfish_dom::Attr { name: name.to_string(), value });
            }
        }
    }
    let styled = styles_of(&doc, intrinsic.0);
    Some(ParsedSvg {
        doc,
        svg_id,
        styled,
        intrinsic,
        natural,
    })
}

/// E137-M1: the computed styles of the SVG file `doc`, `width` wide, if it has a
/// `<style>`, or (E215-M5) a style of what only they have (else the painter needs just its
/// attributes).
// shortcut: no `@import` and no `@font-face`, as an image loads nothing.
fn styles_of(doc: &starfish_dom::Document, width: f32) -> starfish_style::StyledTree {
    let (mut sheets, mut stack, mut styled) = (Vec::new(), vec![doc.root()], false);
    while let Some(id) = stack.pop() {
        let kids = doc.children(id);
        let own = doc.get_attribute(id, "style");
        styled |= own.is_some_and(|s| s.contains("background") || s.contains("mix-blend-mode"));
        if doc.tag_name(id) == Some("style") {
            let text = |&c: &starfish_dom::NodeId| match doc.kind(c) {
                starfish_dom::NodeKind::Text(t) => Some(&**t),
                _ => None,
            };
            let css: String = kids.iter().filter_map(text).collect();
            sheets.push(starfish_css::parse_stylesheet(&css));
        }
        stack.extend(kids.into_iter().rev());
    }
    if sheets.is_empty() && !styled {
        return Default::default();
    }
    starfish_style::style_tree_vp(doc, &sheets, starfish_style::Viewport::from_width(width))
}

/// DFS for the first element whose tag is `svg` (E15-M3).
fn find_svg_root(doc: &starfish_dom::Document) -> Option<starfish_dom::NodeId> {
    let mut stack = vec![doc.root()];
    while let Some(id) = stack.pop() {
        if doc.tag_name(id) == Some("svg") {
            return Some(id);
        }
        // Push children in reverse so the leftmost child is visited first.
        let kids = doc.children(id);
        for c in kids.into_iter().rev() {
            stack.push(c);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use starfish_net::{file_url_from_path, LocalLoader};
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU32, Ordering};

    /// A unique temp subdir for this test process (no external dep).
    fn temp_dir() -> PathBuf {
        static N: AtomicU32 = AtomicU32::new(0);
        let n = N.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("starfish-img-{}-{n}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// A `file://` base URL for a document living directly in `dir`.
    fn base_for(dir: &Path) -> Url {
        file_url_from_path(&dir.join("index.html")).unwrap()
    }

    /// Write a 2×2 RGBA PNG (TL red, TR green, BL blue, BR white). Deterministic.
    fn write_2x2_png(dir: &Path) -> PathBuf {
        use image::{Rgba, RgbaImage};
        let mut img = RgbaImage::new(2, 2);
        img.put_pixel(0, 0, Rgba([255, 0, 0, 255]));
        img.put_pixel(1, 0, Rgba([0, 255, 0, 255]));
        img.put_pixel(0, 1, Rgba([0, 0, 255, 255]));
        img.put_pixel(1, 1, Rgba([255, 255, 255, 255]));
        let path = dir.join("px.png");
        img.save(&path).unwrap();
        path
    }

    /// E215-M6: an image is there once for all densities.
    #[test]
    fn one_file_for_every_density() {
        let dir = temp_dir();
        write_2x2_png(&dir);
        let mut store = ImageStore::new(base_for(&dir), &LocalLoader);
        for (density, width) in [("0.5", 4.0), ("2", 1.0)] {
            let key = format!("px.png{}{density}#starfish-cors", starfish_style::DENSITY);
            assert_eq!(store.resolve(&key), store.resolve("px.png#starfish-cors"));
            assert!(store.get(&key).is_some());
            assert_eq!(starfish_layout::ImageSource::intrinsic_size(&store, &key), Some((width, width)));
        }
        assert_eq!(store.cache.len(), 1);
    }

    #[test]
    fn decodes_2x2_png() {
        let dir = temp_dir();
        write_2x2_png(&dir);
        let mut store = ImageStore::new(base_for(&dir), &LocalLoader);
        let img = store.get("px.png").expect("decoded");
        assert_eq!(img.width, 2);
        assert_eq!(img.height, 2);
        assert_eq!(img.rgba.len(), 16);
        assert_eq!(&img.rgba[0..4], &[255, 0, 0, 255]); // pixel (0,0) red
    }

    #[test]
    fn photos_are_turned_upright() {
        let dir = temp_dir();
        image::RgbImage::new(3, 2).save(dir.join("p.jpg")).unwrap();
        // EXIF 6, "turn it by 90°", after the start-of-image marker.
        let exif = b"\xFF\xE1\0\x22Exif\0\0II*\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0\x06\0\0\0\0\0\0\0";
        let mut bytes = std::fs::read(dir.join("p.jpg")).unwrap();
        bytes.splice(2..2, exif.iter().copied());
        std::fs::write(dir.join("p.jpg"), bytes).unwrap();
        let base = base_for(&dir);
        let mut store = ImageStore::new(base.clone(), &LocalLoader);
        let mut size = |src: &str| store.get(src).map(|i| (i.width, i.height));
        assert_eq!(size("p.jpg"), Some((2, 3)));
        assert_eq!(size(&format!("p.jpg{}", starfish_style::AS_STORED)), Some((3, 2)));
        #[cfg(feature = "js")]
        assert_eq!(super::size(&base.join("p.jpg").unwrap(), &LocalLoader).map(|s| s.concrete()), Some((2.0, 3.0)));
    }

    #[test]
    fn unused_images_above_the_budget_go_oldest_first_and_come_back() {
        let dir = temp_dir();
        write_2x2_png(&dir);
        for name in ["a.png", "b.png", "c.png"] {
            std::fs::copy(dir.join("px.png"), dir.join(name)).unwrap();
        }
        let mut store = ImageStore::new(base_for(&dir), &LocalLoader);
        for name in ["b.png", "a.png", "c.png"] {
            store.next_pass();
            store.get(name);
        }
        let shown = store.get("c.png").unwrap().clone();
        store.put("starfish-frame:1", shown); // a child frame's pixels stay
        store.next_pass();
        store.get("c.png");
        store.evict(32); // a and b: 16 bytes each
        assert!(store.peek("a.png").is_some() && store.peek("b.png").is_some());
        store.evict(16);
        assert!(store.peek("a.png").is_some() && store.peek("b.png").is_none());
        store.evict(0);
        assert!(store.peek("a.png").is_none());
        assert!(store.peek("c.png").is_some() && store.peek("starfish-frame:1").is_some());
        assert_eq!(store.get("b.png").expect("decoded again").width, 2);
    }

    #[test]
    fn missing_file_is_none_and_cached() {
        let dir = temp_dir();
        let mut store = ImageStore::new(base_for(&dir), &LocalLoader);
        assert!(store.get("nope.png").is_none());
        // called twice → still None (cached, no panic).
        assert!(store.get("nope.png").is_none());
    }

    #[test]
    fn non_image_file_is_none() {
        let dir = temp_dir();
        std::fs::write(dir.join("notimg.png"), b"not a png at all").unwrap();
        let mut store = ImageStore::new(base_for(&dir), &LocalLoader);
        assert!(store.get("notimg.png").is_none());
    }

    #[test]
    fn resolve_relative_and_subdir() {
        let dir = temp_dir();
        write_2x2_png(&dir);
        let sub = dir.join("img");
        std::fs::create_dir_all(&sub).unwrap();
        write_2x2_png(&sub);
        let mut store = ImageStore::new(base_for(&dir), &LocalLoader);
        // relative joins base
        assert!(store.get("px.png").is_some());
        // multi-segment relative ref joins too
        assert!(store.get("img/px.png").is_some());
    }

    #[test]
    fn intrinsic_size_via_trait() {
        use starfish_layout::ImageSource;
        let dir = temp_dir();
        write_2x2_png(&dir);
        let mut store = ImageStore::new(base_for(&dir), &LocalLoader);
        store.get("px.png"); // populate
        assert_eq!(store.intrinsic_size("px.png"), Some((2.0, 2.0)));
        assert_eq!(store.intrinsic_size("missing.png"), None);
    }

    // E15-M1: gif / bmp / webp decode (the `image` features are now enabled).
    // We round-trip via `RgbaImage::save(<ext>)` (the encoder ships with each
    // feature) then decode through the store and check intrinsic size + a pixel.

    /// Write a 3×2 RGBA image (TL red) at `dir/<name>`; the extension picks the
    /// encoder.
    fn write_3x2(dir: &Path, name: &str) {
        use image::{Rgba, RgbaImage};
        let mut img = RgbaImage::new(3, 2);
        img.put_pixel(0, 0, Rgba([255, 0, 0, 255]));
        img.save(dir.join(name)).unwrap();
    }

    #[test]
    fn decodes_gif_first_frame() {
        let dir = temp_dir();
        write_3x2(&dir, "g.gif");
        let mut store = ImageStore::new(base_for(&dir), &LocalLoader);
        let img = store.get("g.gif").expect("decoded gif");
        assert_eq!((img.width, img.height), (3, 2));
        assert_eq!(img.rgba.len(), 3 * 2 * 4);
        // GIF is palettized; the TL pixel is fully opaque red.
        assert_eq!(&img.rgba[0..4], &[255, 0, 0, 255]);
    }

    #[test]
    fn decodes_bmp() {
        let dir = temp_dir();
        write_3x2(&dir, "b.bmp");
        let mut store = ImageStore::new(base_for(&dir), &LocalLoader);
        let img = store.get("b.bmp").expect("decoded bmp");
        assert_eq!((img.width, img.height), (3, 2));
        assert_eq!(&img.rgba[0..4], &[255, 0, 0, 255]);
    }

    #[test]
    fn decodes_webp() {
        let dir = temp_dir();
        write_3x2(&dir, "w.webp");
        let mut store = ImageStore::new(base_for(&dir), &LocalLoader);
        let img = store.get("w.webp").expect("decoded webp");
        assert_eq!((img.width, img.height), (3, 2));
        // Lossless webp preserves the exact red TL pixel.
        assert_eq!(&img.rgba[0..4], &[255, 0, 0, 255]);
    }

    // --- E15-M3: <img src=*.svg> parse + intrinsic size ---

    /// Write `svg` markup to `dir/name` and return a store whose pre-pass `get`
    /// has parsed it (mirroring decode_images).
    fn parsed_svg_store<'a>(dir: &Path, name: &str, svg: &str) -> ImageStore<'a> {
        std::fs::write(dir.join(name), svg).unwrap();
        let mut store = ImageStore::new(base_for(dir), &LocalLoader);
        store.get(name); // raster path returns None; SVG path parses + caches.
        store
    }

    #[test]
    fn svg_img_parses_and_peek_svg_some() {
        use starfish_layout::ImageSource;
        let dir = temp_dir();
        let store = parsed_svg_store(
            &dir,
            "c.svg",
            "<svg viewBox='0 0 40 30'><circle cx='20' cy='15' r='10' fill='red'/></svg>",
        );
        let p = store.peek_svg("c.svg").expect("parsed svg");
        // E108-M9: a viewBox gives just the ratio, as large as 300×150 allows.
        assert_eq!(p.intrinsic, (200.0, 150.0));
        assert_eq!(store.natural_size("c.svg").map(|n| (n.width, n.ratio)), Some((None, Some(40.0 / 30.0))));
        // The trait routes SVG `<img>` sizing to the parsed intrinsic, not raster.
        assert_eq!(store.intrinsic_size("c.svg"), Some((200.0, 150.0)));
        // The raster cache never gets an entry for an SVG ref.
        assert!(store.peek("c.svg").is_none());
    }

    #[test]
    fn svg_img_intrinsic_width_only_aspect_from_viewbox() {
        let dir = temp_dir();
        let store = parsed_svg_store(&dir, "w.svg", "<svg width='80' viewBox='0 0 40 30'></svg>");
        // width=80, no height → height derives from viewBox aspect (40:30) → 60.
        assert_eq!(store.peek_svg("w.svg").unwrap().intrinsic, (80.0, 60.0));
    }

    #[test]
    fn svg_img_intrinsic_default_300x150() {
        let dir = temp_dir();
        let store = parsed_svg_store(&dir, "n.svg", "<svg><rect/></svg>");
        // No width/height/viewBox → CSS replaced default 300×150.
        assert_eq!(store.peek_svg("n.svg").unwrap().intrinsic, (300.0, 150.0));
    }

    /// E91-M7: a `data:image/svg+xml` URL (percent-encoded or raw) is an SVG.
    #[test]
    fn data_url_svg_parses() {
        let base = Url::parse("http://site.test/").unwrap();
        let mut store = ImageStore::new(base, &starfish_net::DataLoader);
        for src in [
            "data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' width='10' height='20'%3E%3C/svg%3E",
            "data:image/svg+xml;utf8,<svg width='10' height='20'></svg>",
        ] {
            store.get(src);
            assert_eq!(store.peek_svg(src).expect(src).intrinsic, (10.0, 20.0));
        }
    }
}

#[cfg(test)]
mod e92_tests {
    use super::*;
    use starfish_layout::ImageSource;
    use starfish_net::{LoadError, Resource};
    use std::cell::Cell;

    /// An http-style loader: `/logo` is typed `image/svg+xml`, `/icon` is untyped
    /// `<svg` bytes behind a BOM; counts fetches.
    struct Http {
        hits: Cell<u32>,
    }

    impl ResourceLoader for Http {
        fn fetch(&self, url: &Url) -> Result<Resource, LoadError> {
            self.hits.set(self.hits.get() + 1);
            let (bytes, ct): (&[u8], _) = match url.path() {
                "/logo" => (
                    b"<svg width='40' height='30'></svg>",
                    Some("image/svg+xml; charset=utf-8"),
                ),
                "/icon" => (b"\xEF\xBB\xBF\n <svg viewBox='0 0 16 8'></svg>", None),
                _ => return Err(LoadError::NotFound(url.clone())),
            };
            Ok(Resource {
                bytes: bytes.to_vec(),
                content_type: ct.map(str::to_string),
                final_url: Some(url.clone()),
                headers: Vec::new(),
            })
        }
    }

    #[test]
    fn svg_by_content_type_and_sniff() {
        let loader = Http { hits: Cell::new(0) };
        let mut store = ImageStore::new(Url::parse("http://x.test/page").unwrap(), &loader);
        for src in ["logo", "icon", "logo"] {
            assert!(store.get(src).is_none()); // SVG → not a raster
        }
        assert_eq!(loader.hits.get(), 2); // each URL fetched once
        assert_eq!(store.intrinsic_size("logo"), Some((40.0, 30.0)));
        assert_eq!(store.intrinsic_size("icon"), Some((300.0, 150.0)));
        assert!(store.peek_svg("/logo").is_some());
    }
}
