//! Responsive image source selection (E15-M2): `<img srcset>` density/width
//! descriptors + `sizes`, and `<picture>`/`<source>` (`media`/`type`/`srcset`).
//!
//! The CHOSEN url feeds the existing decode + blit pipeline. The single entry
//! point [`resolve_img_src`] is used by BOTH paint's `decode_images` and the
//! box tree's `<img>` branch, so the decoded URL and the blitted URL agree. A
//! plain `<img src=x>` (no srcset, not under `<picture>`) resolves to `x`
//! exactly as the raw `get_attribute("src")` did — byte-identical output.

use starfish_css::parse_media_query;
use starfish_dom::{Document, NodeId};
use crate::NaturalSize;
use starfish_style::BgImage;
use starfish_style::{media_matches, Viewport};

/// Fixed device-pixel-ratio. The engine has no real DPR yet; 1.0 keeps a plain
/// density-less page selecting the same source it would without responsiveness.
pub const DEVICE_PIXEL_RATIO: f32 = 1.0;

/// One parsed `srcset` candidate: a url with an optional density (`2x`) or
/// width (`640w`) descriptor. At most one descriptor is set (or neither = 1x).
#[derive(Debug, Clone, PartialEq)]
struct Candidate {
    url: String,
    density: Option<f32>,
    width: Option<u32>,
}

/// Parse a `srcset` attribute into candidates (HTML §4.8.4.3.10). A missing or
/// unrecognized descriptor means 1x (None, None). E151-M20: a comma in a URL is a
/// part of it: one ends at white space, or at a comma that ends it.
fn parse_srcset(s: &str) -> Vec<Candidate> {
    let mut out = Vec::new();
    let mut rest = s;
    loop {
        rest = rest.trim_start_matches(|c: char| c.is_ascii_whitespace() || c == ',');
        let end = rest.find(|c: char| c.is_ascii_whitespace()).unwrap_or(rest.len());
        let (url, after) = rest.split_at(end);
        if url.is_empty() {
            return out;
        }
        let bare = url.trim_end_matches(',');
        let (desc, next) = match bare.len() < url.len() {
            true => ("", after),
            false => after.split_once(',').unwrap_or((after, "")),
        };
        let desc = desc.split_whitespace().next();
        let (density, width) = desc.map_or((None, None), parse_descriptor);
        out.push(Candidate { url: bare.to_string(), density, width });
        rest = next;
    }
}

/// Parse a single `srcset` descriptor: `Nx` → density, `Nw` → width. An
/// invalid or non-positive value → (None, None) (treated as 1x).
fn parse_descriptor(d: &str) -> (Option<f32>, Option<u32>) {
    if let Some(num) = d.strip_suffix('x') {
        if let Ok(v) = num.parse::<f32>() {
            if v > 0.0 {
                return (Some(v), None);
            }
        }
    } else if let Some(num) = d.strip_suffix('w') {
        if let Ok(v) = num.parse::<u32>() {
            if v > 0 {
                return (None, Some(v));
            }
        }
    }
    (None, None)
}

/// Resolve the effective image width from a `sizes` attribute against `vp`: the first
/// entry `[<media-condition>] <length>` whose condition matches gives its length in
/// px. `None` if there is none.
/// E151-M20: the length can be a `calc()`, the condition have an `and`.
fn sizes_width(sizes: &str, vp: Viewport) -> Option<f32> {
    let mut depth = 0;
    let comma = |c: char| {
        depth += i32::from(c == '(') - i32::from(c == ')');
        depth <= 0 && c == ','
    };
    for entry in sizes.split(comma).map(str::trim) {
        // The last value: back to a space outside of parentheses.
        let mut depth = 0;
        let space = |c: char| {
            depth += i32::from(c == ')') - i32::from(c == '(');
            depth <= 0 && c.is_ascii_whitespace()
        };
        let (condition, length) = entry.rsplit_once(space).unwrap_or(("", entry));
        let length = match length.strip_suffix('%') {
            Some(n) => n.parse::<f32>().ok().map(|v| v / 100.0 * vp.width),
            None => starfish_css::media_px("calc", length, Some(vp.width)),
        };
        if condition.trim().is_empty() || media_matches(&parse_media_query(condition), vp) {
            if let Some(px) = length.filter(|v| *v >= 0.0) {
                return Some(px);
            }
        }
    }
    None
}

/// Pick the best candidate url for `vp` + `dpr`, or `None` if `cands` is empty.
///
/// WIDTH mode (any candidate has a `w` descriptor): the effective width is
/// `sizes_width(sizes, vp)` (else `vp.width`); `target = eff * dpr`. Choose the
/// candidate with `width >= target` having the smallest width; if none reaches
/// the target, the largest width.
///
/// DENSITY mode (otherwise): missing density counts as 1.0. Choose density
/// `>= dpr` with the smallest density; if none, the largest density.
///
/// E215-M6: with how many pixels of the file are one px of the page.
fn select_candidate(
    cands: Vec<Candidate>,
    sizes: Option<&str>,
    vp: Viewport,
    dpr: f32,
) -> Option<(String, f32)> {
    if cands.is_empty() {
        return None;
    }
    let width_mode = cands.iter().any(|c| c.width.is_some());
    if width_mode {
        let eff = sizes.and_then(|s| sizes_width(s, vp)).unwrap_or(vp.width);
        let target = eff * dpr;
        // Candidates without a `w` descriptor have no width → ignored here.
        let widthed: Vec<&Candidate> = cands.iter().filter(|c| c.width.is_some()).collect();
        let above = widthed
            .iter()
            .filter(|c| c.width.unwrap() as f32 >= target)
            .min_by_key(|c| c.width.unwrap());
        let chosen = above.or_else(|| widthed.iter().max_by_key(|c| c.width.unwrap()));
        chosen.map(|c| (c.url.clone(), if eff > 0.0 { c.width.unwrap() as f32 / eff } else { 1.0 }))
    } else {
        let density = |c: &Candidate| c.density.unwrap_or(1.0);
        let above = cands
            .iter()
            .filter(|c| density(c) >= dpr)
            .min_by(|a, b| density(a).partial_cmp(&density(b)).unwrap());
        let chosen = above.or_else(|| {
            cands
                .iter()
                .max_by(|a, b| density(a).partial_cmp(&density(b)).unwrap())
        });
        chosen.map(|c| (c.url.clone(), density(c)))
    }
}

/// Whether a `<source type>` names an image MIME this engine can decode.
fn is_supported_image_mime(t: &str) -> bool {
    matches!(
        t.trim().to_ascii_lowercase().as_str(),
        "image/png" | "image/jpeg" | "image/jpg" | "image/gif" | "image/webp" | "image/bmp"
    )
}

/// If `img_id` is inside a `<picture>`, walk the `<source>` children BEFORE it
/// in document order; the first source that (a) has a supported/absent `type`,
/// (b) has a matching/absent `media`, and (c) yields a candidate from its
/// `srcset` wins. Returns `None` if `img_id` is not under `<picture>` or no
/// source produced a url.
fn picture_source_url(doc: &Document, img_id: NodeId, vp: Viewport, dpr: f32) -> Option<(String, f32)> {
    let parent = doc.parent(img_id)?;
    if doc.tag_name(parent) != Some("picture") {
        return None;
    }
    for child in doc.children(parent) {
        if child == img_id {
            break; // only sources BEFORE the <img> apply.
        }
        if doc.tag_name(child) != Some("source") {
            continue;
        }
        if let Some(t) = doc.get_attribute(child, "type") {
            if !is_supported_image_mime(t) {
                continue;
            }
        }
        if let Some(m) = doc.get_attribute(child, "media") {
            if !media_matches(&parse_media_query(m), vp) {
                continue;
            }
        }
        let Some(srcset) = doc.get_attribute(child, "srcset") else {
            continue; // a matching <source> with no srcset → try the next.
        };
        let sizes = doc.get_attribute(child, "sizes");
        if let Some(url) = select_candidate(parse_srcset(srcset), sizes, vp, dpr) {
            return Some(url);
        }
        // Matching source but no candidate → continue to the next source.
    }
    None
}

/// Resolve the url an `<img>` should decode + blit, for `vp` + `dpr`:
/// 1. a winning `<picture>`/`<source>` url, else
/// 2. the `<img srcset>` best candidate, else
/// 3. the raw `<img src>` (byte-identical fallback; `None` if absent → no box).
///
/// Used identically by paint's `decode_images` and the box tree's `<img>`
/// branch, so the decoded url == the blitted url.
pub fn resolve_img_src(doc: &Document, img_id: NodeId, vp: Viewport, dpr: f32) -> Option<String> {
    resolve(doc, img_id, vp, dpr).map(|(url, _)| url)
}

fn resolve(doc: &Document, img_id: NodeId, vp: Viewport, dpr: f32) -> Option<(String, f32)> {
    if let Some(url) = picture_source_url(doc, img_id, vp, dpr) {
        return Some(url);
    }
    if let Some(srcset) = doc.get_attribute(img_id, "srcset") {
        let sizes = doc.get_attribute(img_id, "sizes");
        if let Some(url) = select_candidate(parse_srcset(srcset), sizes, vp, dpr) {
            return Some(url);
        }
    }
    doc.get_attribute(img_id, "src").map(|src| (src.to_string(), 1.0))
}

/// E145-M7: at the end of the URL of an image that is asked for with CORS: with
/// cookies, and without. (Before `starfish_style::AS_STORED`.)
const CORS: [(&str, &str); 2] =
    [("use-credentials", "#starfish-cors-cookies"), ("anonymous", "#starfish-cors")];

/// E145-M7: what the image element `id` shows: another file than an element without
/// `crossorigin` does, as the server may refuse one of them.
pub fn image_key(doc: &Document, id: NodeId, vp: Viewport) -> Option<String> {
    let (mut src, density) = resolve(doc, id, vp, DEVICE_PIXEL_RATIO)?;
    if density != 1.0 {
        src += &format!("{}{density}", starfish_style::DENSITY); // E215-M6
    }
    let Some(mode) = doc.get_attribute(id, "crossorigin") else {
        return Some(src);
    };
    let cookies = usize::from(!mode.eq_ignore_ascii_case(CORS[0].0));
    Some(src + CORS[cookies].1)
}

/// E215-M3: the image an `<embed>` or an `<object>` shows, as its `type` or its URL says.
// shortcut: one without a `type` whose URL has no extension of an image stays a box with its
// URL; ask the server for the type when a page has one.
pub fn embedded_image(doc: &Document, id: NodeId) -> Option<&str> {
    let src = doc.get_attribute(id, match doc.tag_name(id)? {
        "embed" => "src",
        "object" => "data",
        _ => return None,
    })?;
    let kind = doc.get_attribute(id, "type").map(|t| t.trim().to_ascii_lowercase()).filter(|t| !t.is_empty());
    let path = src.split(['?', '#']).next().unwrap_or(src).to_ascii_lowercase();
    let named = path.starts_with("data:image/")
        || [".png", ".jpg", ".jpeg", ".gif", ".webp", ".bmp", ".svg"].iter().any(|e| path.ends_with(e));
    kind.map_or(named, |t| t.starts_with("image/")).then_some(src)
}

/// E212-M3: `image` with its files asked for as a shape needs it: where the lines go tells
/// the page of the pixels, so another origin has to allow that.
pub fn shape_image(image: &BgImage) -> BgImage {
    match image {
        BgImage::Url(src) => BgImage::Url(format!("{src}{}", CORS[1].1)),
        BgImage::CrossFade(parts) => {
            BgImage::CrossFade(parts.iter().map(|(i, w)| (shape_image(i), *w)).collect())
        }
        other => other.clone(),
    }
}

/// The URL in a key of an image, and the `crossorigin` it is asked for with.
pub fn image_file(key: &str) -> (&str, Option<&'static str>) {
    let key = key.strip_suffix(starfish_style::AS_STORED).unwrap_or(key);
    let mut found = CORS.iter().filter_map(|(mode, mark)| Some((key.strip_suffix(mark)?, *mode)));
    let (key, mode) = found.next().map_or((key, None), |(url, mode)| (url, Some(mode)));
    (key.rsplit_once(starfish_style::DENSITY).map_or(key, |(url, _)| url), mode)
}

/// E215-M6: the `size` in px of an image whose file is that large.
pub fn at_density(key: &str, size: NaturalSize) -> NaturalSize {
    let density = key.rsplit_once(starfish_style::DENSITY).and_then(|(_, d)| d.split('#').next()?.parse().ok());
    let at: f32 = density.unwrap_or(1.0);
    NaturalSize { width: size.width.map(|w| w / at), height: size.height.map(|h| h / at), ..size }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// E215-M6
    #[test]
    fn keys_of_images() {
        let key = |end: &str| format!("a.png{}0.5{end}", starfish_style::DENSITY);
        let whole = key(&format!("{}{}", CORS[1].1, starfish_style::AS_STORED));
        assert_eq!(image_file(&whole), ("a.png", Some("anonymous")));
        assert_eq!(image_file(&key("")), ("a.png", None));
        for key in [whole, key("")] {
            assert_eq!(at_density(&key, NaturalSize::of(4.0, 2.0)), NaturalSize::of(8.0, 4.0));
        }
        assert_eq!(at_density("a.png", NaturalSize::of(4.0, 2.0)), NaturalSize::of(4.0, 2.0));
    }

    fn vp(w: f32) -> Viewport {
        Viewport::from_width(w)
    }

    /// E151-M20
    #[test]
    fn commas_in_urls_and_math_in_sizes() {
        let urls = |s: &str| {
            let list = parse_srcset(s).into_iter().map(|c| (c.url, c.density, c.width));
            list.collect::<Vec<_>>()
        };
        let one = |u: &str, d, w| (u.to_string(), d, w);
        let want = [
            one("/w_4,h_3/a.jpg", None, Some(400)),
            one("b.jpg", None, None),
            one("c.jpg", Some(2.0), None),
        ];
        assert_eq!(urls("/w_4,h_3/a.jpg 400w, b.jpg, c.jpg 2x"), want);
        let data = "data:image/gif;base64,R0lG==";
        assert_eq!(urls(data), [one(data, None, None)]);
        assert_eq!(urls(" , "), []);
        let vp = Viewport::from_width(1000.0);
        let width = |s: &str| sizes_width(s, vp);
        assert_eq!(width("(max-width: 600px) 100vw, calc((100vw - 40px) / 3)"), Some(320.0));
        assert_eq!(width("(min-width: 600px) and (max-width: 1200px) 30rem, 10px"), Some(480.0));
        assert_eq!(width("(min-width: 600px) min(50vw, 300px), 10px"), Some(300.0));
        let each = ["50%", "auto, 20em", "nonsense"].map(width);
        assert_eq!(each, [Some(500.0), Some(320.0), None]);
    }

    #[test]
    fn parse_srcset_density_width_bare() {
        let c = parse_srcset("a.png 1x, b.png 2x");
        assert_eq!(
            c[0],
            Candidate {
                url: "a.png".into(),
                density: Some(1.0),
                width: None
            }
        );
        assert_eq!(
            c[1],
            Candidate {
                url: "b.png".into(),
                density: Some(2.0),
                width: None
            }
        );

        let c = parse_srcset("s.png 320w, l.png 640w");
        assert_eq!(
            c[0],
            Candidate {
                url: "s.png".into(),
                density: None,
                width: Some(320)
            }
        );
        assert_eq!(
            c[1],
            Candidate {
                url: "l.png".into(),
                density: None,
                width: Some(640)
            }
        );

        // bare url (no descriptor) → 1x.
        let c = parse_srcset("only.png");
        assert_eq!(
            c[0],
            Candidate {
                url: "only.png".into(),
                density: None,
                width: None
            }
        );

        // malformed descriptor → treated as 1x, not skipped.
        let c = parse_srcset("x.png foo, , y.png 0x");
        assert_eq!(c.len(), 2);
        assert_eq!(c[0].url, "x.png");
        assert_eq!((c[0].density, c[0].width), (None, None));
        assert_eq!((c[1].density, c[1].width), (None, None));
    }

    #[test]
    fn select_candidate_density() {
        let cands = || parse_srcset("a.png 1x, b.png 2x");
        // dpr 1 → smallest density >= 1 → 1x.
        assert_eq!(
            select_candidate(cands(), None, vp(800.0), 1.0),
            Some(("a.png".to_string(), 1.0))
        );
        // dpr 2 → smallest density >= 2 → 2x.
        assert_eq!(
            select_candidate(cands(), None, vp(800.0), 2.0),
            Some(("b.png".to_string(), 2.0))
        );
        // dpr 3 → none >= 3 → largest density (2x).
        assert_eq!(
            select_candidate(cands(), None, vp(800.0), 3.0),
            Some(("b.png".to_string(), 2.0))
        );
    }

    #[test]
    fn select_candidate_width_with_sizes() {
        let cands = || parse_srcset("s.png 300w, m.png 500w, l.png 640w");
        let sizes = "(max-width:600px) 100vw, 50vw";
        // vp 500: media matches → 100vw = 500; target 500*1 = 500 → smallest >= 500 = 500 (m).
        assert_eq!(
            select_candidate(cands(), Some(sizes), vp(500.0), 1.0),
            Some(("m.png".to_string(), 500.0 / 500.0))
        );
        // vp 800: media (max-width:600) fails → default 50vw = 400; target 400 →
        // smallest >= 400 = 500 (m).
        assert_eq!(
            select_candidate(cands(), Some(sizes), vp(800.0), 1.0),
            Some(("m.png".to_string(), 500.0 / 400.0))
        );
        // no sizes → eff = vp.width.
        // vp 280: target 280 → smallest >= 280 = 300 (s).
        assert_eq!(
            select_candidate(cands(), None, vp(280.0), 1.0),
            Some(("s.png".to_string(), 300.0 / 280.0))
        );
    }

    #[test]
    fn select_candidate_empty() {
        assert_eq!(select_candidate(Vec::new(), None, vp(800.0), 1.0), None);
    }

    #[test]
    fn sizes_width_parsing() {
        let v = vp(1000.0);
        // first matching condition wins.
        assert_eq!(sizes_width("(max-width:600px) 100vw, 50vw", v), Some(500.0)); // default 50vw.
        assert_eq!(sizes_width("(min-width:600px) 25vw, 50vw", v), Some(250.0)); // first matches.
                                                                                 // bare default.
        assert_eq!(sizes_width("300px", v), Some(300.0));
        // percent against width.
        assert_eq!(sizes_width("40%", v), Some(400.0));
        // unparsable → None.
        assert_eq!(sizes_width("auto", v), None);
    }

    #[test]
    fn is_supported_image_mime_basic() {
        assert!(is_supported_image_mime("image/png"));
        assert!(is_supported_image_mime("  IMAGE/JPEG "));
        assert!(is_supported_image_mime("image/webp"));
        assert!(!is_supported_image_mime("image/avif"));
        assert!(!is_supported_image_mime("text/html"));
    }
}
