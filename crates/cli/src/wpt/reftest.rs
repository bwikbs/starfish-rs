//! Reftest runner (E97-M3): the test and its `<link rel=match|mismatch>`
//! references are each rendered by a child `starfish render --wpt` into an
//! 800×600 viewport and compared pixel by pixel, exactly unless a
//! `<meta name=fuzzy>` allows a difference. Semantics follow wptrunner: any
//! one `match` reference must match, every `mismatch` reference must differ,
//! and a matching reference that has references of its own must satisfy them
//! too (a reference chain).

use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

use starfish_net::{ResourceLoader, RouterLoader, Url};
use starfish_paint::Pixmap;

use super::{run_child, RunOptions, TestResult, WptKind, WptOutcome};

/// WPT's reftest window.
const WIDTH: usize = 800;
const HEIGHT: usize = 600;

/// How many levels of a reference's own references are followed.
// shortcut: deeper chains are cut (the last reference counts as a leaf),
// raise if a list relies on longer chains.
const CHAIN_DEPTH: usize = 2;

/// An 800×600 screenshot: RGB bytes, row-major.
type Shot = Vec<u8>;

/// Run one reftest URL.
pub fn run_one(url: &str, opts: &RunOptions) -> TestResult {
    // E97-M3: the whole test (all its renders) shares one `--timeout` budget.
    let start = Instant::now();
    let deadline = start + opts.timeout;
    let loader = RouterLoader::for_wpt(opts.timeout);
    let fetch = |u: &Url| {
        let res = loader.fetch(u).ok()?;
        Some(String::from_utf8_lossy(&res.bytes).into_owned())
    };
    let outcome = match Url::parse(url) {
        Ok(u) => judge(&u, &fetch, &|u| screenshot(u, deadline)),
        Err(_) => WptOutcome::Error,
    };
    TestResult {
        url: url.to_string(),
        kind: WptKind::Reftest,
        outcome,
        subtests: Vec::new(),
        ms: start.elapsed().as_millis() as u64,
    }
}

/// The verdict for `test`: `html` fetches a page's source (for its
/// references and fuzziness), `shot` renders a page. A render that times out,
/// crashes or fails decides the test as that outcome.
fn judge(
    test: &Url,
    html: &dyn Fn(&Url) -> Option<String>,
    shot: &dyn Fn(&Url) -> Result<Shot, WptOutcome>,
) -> WptOutcome {
    let Some(text) = html(test) else {
        return WptOutcome::Error;
    };
    let mut meta = Meta::parse(&text, test);
    // E140-M1: the variant of a test is its references', too (WPT's manifest).
    if test.query().is_some() {
        let keys = meta.fuzzy.iter_mut().filter_map(|f| f.0.as_mut());
        for r in meta.refs.iter_mut().map(|r| &mut r.0).chain(keys) {
            if r.query().is_none() {
                r.set_query(test.query());
            }
        }
    }
    if meta.refs.is_empty() {
        // Not a reftest.
        return WptOutcome::Error;
    }
    let check = || satisfies(&shot(test)?, &meta, html, shot, CHAIN_DEPTH);
    match check() {
        Ok(true) => WptOutcome::Pass,
        Ok(false) => WptOutcome::Fail,
        Err(o) => o,
    }
}

/// Whether `image` (the screenshot of the page `meta` describes) satisfies
/// its references, following chains `depth` more levels.
fn satisfies(
    image: &Shot,
    meta: &Meta,
    html: &dyn Fn(&Url) -> Option<String>,
    shot: &dyn Fn(&Url) -> Result<Shot, WptOutcome>,
    depth: usize,
) -> Result<bool, WptOutcome> {
    // Mismatches first: each must differ; then any one match suffices.
    let mut refs: Vec<&(Url, bool)> = meta.refs.iter().filter(|r| !r.1).collect();
    refs.extend(meta.refs.iter().filter(|r| r.1));
    let mut any_match = None;
    for (url, is_match) in refs {
        if *is_match && any_match == Some(true) {
            break;
        }
        let ref_meta = Meta::parse(&html(url).ok_or(WptOutcome::Error)?, url);
        let ref_image = shot(url)?;
        // The test's fuzziness for this reference, else the reference's own.
        let fuzzy = meta.fuzzy_for(url).or_else(|| ref_meta.fuzzy_for(url));
        let equal = same(image, &ref_image, fuzzy);
        if !*is_match {
            if equal {
                return Ok(false);
            }
            continue;
        }
        let chain_ok = !equal
            || depth == 0
            || ref_meta.refs.is_empty()
            || satisfies(&ref_image, &ref_meta, html, shot, depth - 1)?;
        any_match = Some(equal && chain_ok);
    }
    Ok(any_match.unwrap_or(true))
}

/// Allowed difference: inclusive ranges of the largest per-channel
/// difference and of the number of differing pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Fuzzy {
    max_difference: (u32, u32),
    total_pixels: (u32, u32),
}

/// What a page's source says about its reftest.
#[derive(Debug, Default)]
struct Meta {
    /// `(reference, is_match)` in document order.
    refs: Vec<(Url, bool)>,
    /// `<meta name=fuzzy>`: keyed to one reference (`ref.html:…`) or not.
    fuzzy: Vec<(Option<Url>, Fuzzy)>,
}

impl Meta {
    // shortcut: a scan of `<link>` / `<meta>` start tags, not an HTML parse
    // (tags in comments or script strings count, entities stay encoded);
    // use the html crate if a list trips on it.
    fn parse(html: &str, base: &Url) -> Meta {
        let mut meta = Meta::default();
        for (name, attrs) in start_tags(html) {
            let attr = |k: &str| attrs.iter().find(|a| a.0 == k).map(|a| a.1.as_str());
            if name == "link" {
                let rel = attr("rel").unwrap_or("");
                let is = |t: &str| {
                    rel.split_ascii_whitespace()
                        .any(|r| r.eq_ignore_ascii_case(t))
                };
                let href = attr("href").and_then(|h| base.join(h.trim()).ok());
                if let Some(href) = href.filter(|_| is("match") || is("mismatch")) {
                    meta.refs.push((href, is("match")));
                }
            } else if attr("name").is_some_and(|n| n.eq_ignore_ascii_case("fuzzy")) {
                if let Some(f) = attr("content").and_then(|c| parse_fuzzy(c, base)) {
                    meta.fuzzy.push(f);
                }
            }
        }
        meta
    }

    /// The fuzziness for comparing against `reference`: keyed to it, else
    /// unkeyed.
    fn fuzzy_for(&self, reference: &Url) -> Option<Fuzzy> {
        let keyed = self.fuzzy.iter().find(|f| f.0.as_ref() == Some(reference));
        keyed
            .or_else(|| self.fuzzy.iter().find(|f| f.0.is_none()))
            .map(|f| f.1)
    }
}

/// A `<meta name=fuzzy content>`: `[ref.html:]maxDifference=a-b;totalPixels=c-d`,
/// names optional (then positional), a single number `n` meaning `n-n`.
fn parse_fuzzy(content: &str, base: &Url) -> Option<(Option<Url>, Fuzzy)> {
    let (key, value) = match content.rsplit_once(':') {
        Some((k, v)) => (Some(base.join(k.trim()).ok()?), v),
        None => (None, content),
    };
    let (mut named, mut positional) = ([None, None], Vec::new());
    for part in value.split(';') {
        let (name, range) = match part.split_once('=') {
            Some((n, r)) => (Some(n.trim()), r),
            None => (None, part),
        };
        let (lo, hi) = range.split_once('-').unwrap_or((range, range));
        let range = (lo.trim().parse().ok()?, hi.trim().parse().ok()?);
        match name {
            Some("maxDifference") => named[0] = Some(range),
            Some("totalPixels") => named[1] = Some(range),
            Some(_) => return None,
            None => positional.push(range),
        }
    }
    let mut positional = positional.into_iter();
    let mut take = |slot: Option<(u32, u32)>| slot.or_else(|| positional.next());
    let fuzzy = Fuzzy {
        max_difference: take(named[0])?,
        total_pixels: take(named[1])?,
    };
    (positional.next().is_none()).then_some((key, fuzzy))
}

/// `(largest per-channel difference, differing pixels)` between two shots.
fn differences(a: &[u8], b: &[u8]) -> (u32, u32) {
    let (mut max, mut pixels) = (0, 0);
    for (pa, pb) in a.chunks_exact(3).zip(b.chunks_exact(3)) {
        let d = pa
            .iter()
            .zip(pb)
            .map(|(x, y)| x.abs_diff(*y))
            .max()
            .unwrap_or(0);
        if d > 0 {
            max = max.max(d as u32);
            pixels += 1;
        }
    }
    (max, pixels)
}

/// Whether two shots are equal within `fuzzy` (wptrunner's rule: a range
/// starting at 0 also accepts no difference at all).
fn same(a: &[u8], b: &[u8], fuzzy: Option<Fuzzy>) -> bool {
    let (max, pixels) = differences(a, b);
    let Some(f) = fuzzy else {
        return pixels == 0;
    };
    let within = |v: u32, (lo, hi): (u32, u32)| lo <= v && v <= hi;
    (pixels == 0 && f.total_pixels.0 == 0)
        || (max == 0 && f.max_difference.0 == 0)
        || (within(max, f.max_difference) && within(pixels, f.total_pixels))
}

/// Render `url` in a child process and take its 800×600 viewport.
// shortcut: `render` drains load events, timers and animation frames in
// virtual time before painting, which stands in for waiting on
// `reftest-wait` (E129-M1: `TestRendered` is fired at a page that settles
// with it); a wait class a test never clears is not seen (WPT would
// time out) — report it from `render` if such tests turn up.
// shortcut: every test renders its references again (no cache across tests),
// cache shots by URL if list runs get too slow.
fn screenshot(url: &Url, deadline: Instant) -> Result<Shot, WptOutcome> {
    static SEQ: AtomicUsize = AtomicUsize::new(0);
    let left = deadline.saturating_duration_since(Instant::now());
    if left.is_zero() {
        return Err(WptOutcome::Timeout);
    }
    let png = std::env::temp_dir().join(format!(
        "starfish-reftest-{}-{}.png",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    let png_arg = png.to_string_lossy();
    let secs = left.as_secs().max(1).to_string();
    let width = WIDTH.to_string();
    let args = ["render", url.as_str(), "-o", &png_arg, "--wpt"];
    let run = run_child(
        &[&args[..], &["--width", &width, "--timeout", &secs]].concat(),
        left,
    );
    let result = match run.status {
        _ if run.timed_out => Err(WptOutcome::Timeout),
        // A signal, or a Rust panic's exit code.
        None | Some(101) => Err(WptOutcome::Crash),
        Some(0) => load_viewport(&png).ok_or(WptOutcome::Error),
        Some(_) => Err(WptOutcome::Error),
    };
    let _ = std::fs::remove_file(&png);
    result
}

fn load_viewport(png: &Path) -> Option<Shot> {
    Some(viewport(&Pixmap::load_png(png).ok()?))
}

/// The page-sized `pixmap` as an 800×600 window: cropped, padded with white,
/// translucent pixels composited on white.
fn viewport(pixmap: &Pixmap) -> Shot {
    let mut shot = vec![255; WIDTH * HEIGHT * 3];
    let (w, h) = (pixmap.width() as usize, pixmap.height() as usize);
    for y in 0..h.min(HEIGHT) {
        for x in 0..w.min(WIDTH) {
            let p = pixmap.pixels()[y * w + x];
            let (a, o) = (p.alpha(), (y * WIDTH + x) * 3);
            // Premultiplied: over white is c + (255 - a).
            shot[o] = p.red() + (255 - a);
            shot[o + 1] = p.green() + (255 - a);
            shot[o + 2] = p.blue() + (255 - a);
        }
    }
    shot
}

/// `(local name, attributes)` of each `<link>` / `<meta>` start tag, names
/// lower-cased (`h:link` in SVG tests counts as `link`).
fn start_tags(html: &str) -> Vec<(String, Vec<(String, String)>)> {
    let mut tags = Vec::new();
    let mut rest = html;
    let stop = |c: char| c.is_ascii_whitespace() || c == '/' || c == '>';
    while let Some(i) = rest.find('<') {
        rest = &rest[i + 1..];
        let end = rest.find(stop).unwrap_or(rest.len());
        let name = rest[..end].to_ascii_lowercase();
        let local = name.rsplit(':').next().unwrap_or("").to_string();
        if local != "link" && local != "meta" {
            continue;
        }
        rest = &rest[end..];
        let mut attrs = Vec::new();
        loop {
            rest = rest.trim_start_matches(|c: char| c.is_ascii_whitespace() || c == '/');
            if rest.is_empty() || rest.starts_with('>') {
                break;
            }
            let n = rest
                .find(|c: char| stop(c) || c == '=')
                .unwrap_or(rest.len());
            let key = rest[..n].to_ascii_lowercase();
            rest = rest[n..].trim_start();
            let mut value = "";
            if let Some(r) = rest.strip_prefix('=') {
                let r = r.trim_start();
                (value, rest) = match r.chars().next() {
                    Some(q @ ('"' | '\'')) => {
                        let body = &r[1..];
                        let e = body.find(q).unwrap_or(body.len());
                        (&body[..e], body.get(e + 1..).unwrap_or(""))
                    }
                    _ => {
                        let e = r
                            .find(|c: char| c.is_ascii_whitespace() || c == '>')
                            .unwrap_or(r.len());
                        r.split_at(e)
                    }
                };
            }
            attrs.push((key, value.to_string()));
        }
        tags.push((local, attrs));
    }
    tags
}

#[cfg(test)]
mod e97_tests {
    use super::*;
    use std::collections::HashMap;

    fn url(s: &str) -> Url {
        Url::parse(&format!("http://web-platform.test:8000/css/{s}")).unwrap()
    }

    fn solid(rgb: [u8; 3]) -> Shot {
        rgb.repeat(WIDTH * HEIGHT)
    }

    /// `solid(base)` with the first `n` pixels set to `rgb`.
    fn with_pixels(base: [u8; 3], n: usize, rgb: [u8; 3]) -> Shot {
        let mut s = solid(base);
        s[..n * 3].copy_from_slice(&rgb.repeat(n));
        s
    }

    /// Judge `test` among `pages`: `(name, source, shot)`.
    fn run(pages: &[(&str, &str, Shot)]) -> WptOutcome {
        let html: HashMap<Url, String> =
            pages.iter().map(|p| (url(p.0), p.1.to_string())).collect();
        let shots: HashMap<Url, Shot> = pages.iter().map(|p| (url(p.0), p.2.clone())).collect();
        judge(&url(pages[0].0), &|u| html.get(u).cloned(), &|u| {
            shots.get(u).cloned().ok_or(WptOutcome::Error)
        })
    }

    const WHITE: [u8; 3] = [255, 255, 255];
    const GREEN: [u8; 3] = [0, 128, 0];

    #[test]
    fn same_image_passes_match_and_fails_mismatch() {
        let m = r#"<link rel="match" href="ref.html">"#;
        assert_eq!(
            run(&[("t.html", m, solid(GREEN)), ("ref.html", "", solid(GREEN))]),
            WptOutcome::Pass
        );
        let mm = "<link rel=mismatch href=ref.html>";
        assert_eq!(
            run(&[("t.html", mm, solid(GREEN)), ("ref.html", "", solid(GREEN))]),
            WptOutcome::Fail
        );
    }

    /// E140-M1: a reference is rendered with the variant of its test.
    #[test]
    fn a_reference_takes_the_variant() {
        let m = "<link rel=match href=ref.html><meta name=fuzzy content='ref.html:0-1;0-9'>";
        let near = with_pixels(GREEN, 9, [0, 129, 0]);
        let pages = [
            ("t.html?class=a", m, solid(GREEN)),
            ("ref.html", "", solid(WHITE)),
            ("ref.html?class=a", "", near),
        ];
        assert_eq!(run(&pages), WptOutcome::Pass);
    }

    #[test]
    fn different_image_fails_match_and_passes_mismatch() {
        let one_off = with_pixels(GREEN, 1, [0, 129, 0]);
        let m = "<link rel=match href=ref.html>";
        assert_eq!(
            run(&[
                ("t.html", m, one_off.clone()),
                ("ref.html", "", solid(GREEN))
            ]),
            WptOutcome::Fail
        );
        let mm = "<link rel='mismatch' href='ref.html'/>";
        assert_eq!(
            run(&[("t.html", mm, one_off), ("ref.html", "", solid(GREEN))]),
            WptOutcome::Pass
        );
    }

    #[test]
    fn fuzzy_allows_bounded_difference() {
        let diff = with_pixels(GREEN, 50, [0, 130, 0]); // 50 pixels, 2 off
        let t = |fuzzy: &str| {
            let src = format!("<link rel=match href=ref.html><meta name=fuzzy content='{fuzzy}'>");
            run(&[
                ("t.html", &src, diff.clone()),
                ("ref.html", "", solid(GREEN)),
            ])
        };
        assert_eq!(t("maxDifference=0-2;totalPixels=0-50"), WptOutcome::Pass);
        assert_eq!(t("2;50"), WptOutcome::Pass);
        assert_eq!(t("0-1;0-100"), WptOutcome::Fail, "difference too large");
        assert_eq!(t("0-2;0-49"), WptOutcome::Fail, "too many pixels");
        assert_eq!(t("3-4;10-100"), WptOutcome::Fail, "below the minimum");
        assert_eq!(
            t("other.html:0-2;0-50"),
            WptOutcome::Fail,
            "keyed to another ref"
        );
        assert_eq!(t("ref.html:0-2;0-50"), WptOutcome::Pass);
        // On the reference instead of the test.
        let ref_src = "<meta name=fuzzy content='0-2;0-50'>";
        let m = "<link rel=match href=ref.html>";
        assert_eq!(
            run(&[("t.html", m, diff), ("ref.html", ref_src, solid(GREEN))]),
            WptOutcome::Pass
        );
    }

    #[test]
    fn fuzzy_parsing() {
        let base = url("a/t.html");
        let f = |c: &str| parse_fuzzy(c, &base);
        let fz = |a, b, c, d| Fuzzy {
            max_difference: (a, b),
            total_pixels: (c, d),
        };
        assert_eq!(
            f("maxDifference=0-1; totalPixels=0-7600"),
            Some((None, fz(0, 1, 0, 7600)))
        );
        assert_eq!(
            f("totalPixels=5;maxDifference=1-3"),
            Some((None, fz(1, 3, 5, 5)))
        );
        assert_eq!(f("15;300"), Some((None, fz(15, 15, 300, 300))));
        assert_eq!(
            f("ref.html:10-15;200-300"),
            Some((Some(url("a/ref.html")), fz(10, 15, 200, 300)))
        );
        assert_eq!(f("1;2;3"), None);
        assert_eq!(f("1"), None);
        assert_eq!(f("bogus=1;2"), None);
        assert_eq!(f("x-y;2"), None);
    }

    #[test]
    fn match_refs_any_mismatch_refs_all() {
        let src = "<link rel=match href=a.html><link rel=match href=b.html>\
                   <link rel=mismatch href=c.html>";
        let red = [255, 0, 0];
        let pages = |c: Shot| {
            run(&[
                ("t.html", src, solid(GREEN)),
                ("a.html", "", solid(red)),
                ("b.html", "", solid(GREEN)),
                ("c.html", "", c),
            ])
        };
        assert_eq!(pages(solid(WHITE)), WptOutcome::Pass);
        assert_eq!(pages(solid(GREEN)), WptOutcome::Fail);
    }

    #[test]
    fn reference_chain_is_followed() {
        let t = "<link rel=match href=ref.html>";
        let r = "<link rel=mismatch href=ref2.html>";
        let chain = |ref2: Shot| {
            run(&[
                ("t.html", t, solid(GREEN)),
                ("ref.html", r, solid(GREEN)),
                ("ref2.html", "", ref2),
            ])
        };
        assert_eq!(chain(solid(WHITE)), WptOutcome::Pass);
        assert_eq!(chain(solid(GREEN)), WptOutcome::Fail);
    }

    #[test]
    fn render_failures_and_non_reftests() {
        let m = "<link rel=match href=ref.html>";
        let html = |u: &Url| {
            Some(if u.path().ends_with("t.html") {
                m.into()
            } else {
                String::new()
            })
        };
        let timeout = judge(&url("t.html"), &html, &|_| Err(WptOutcome::Timeout));
        assert_eq!(timeout, WptOutcome::Timeout);
        assert_eq!(
            run(&[("t.html", "<p>no refs", solid(GREEN))]),
            WptOutcome::Error
        );
        assert_eq!(
            judge(&url("t.html"), &|_| None, &|_| Ok(solid(GREEN))),
            WptOutcome::Error
        );
    }

    #[test]
    fn tag_scan_reads_xhtml_svg_and_unquoted() {
        let base = url("t.xht");
        let src = "<html:link rel=\"match\" href=\"r1.xht\"/>\
                   <LINK REL='author match' HREF=r2.html>\
                   <link rel=stylesheet href=s.css><meta charset=utf-8>\
                   <meta name=\"fuzzy\" content=\"0-3;0-3\" />";
        let m = Meta::parse(src, &base);
        let refs: Vec<_> = m
            .refs
            .iter()
            .map(|(u, k)| (u.path().to_string(), *k))
            .collect();
        assert_eq!(
            refs,
            [
                ("/css/r1.xht".to_string(), true),
                ("/css/r2.html".to_string(), true)
            ]
        );
        assert_eq!(
            m.fuzzy_for(&url("r1.xht")).map(|f| f.total_pixels),
            Some((0, 3))
        );
    }

    #[test]
    fn viewport_crops_pads_and_composites_on_white() {
        let mut short = Pixmap::new(800, 10).unwrap();
        for px in short.data_mut().chunks_exact_mut(4) {
            px.copy_from_slice(&[0, 128, 0, 255]);
        }
        let shot = viewport(&short);
        let row10 = 10 * WIDTH * 3;
        assert_eq!(
            (&shot[..3], &shot[row10..row10 + 3]),
            (&GREEN[..], &WHITE[..])
        );
        // Half-transparent black (premultiplied 0) over white.
        let mut half = Pixmap::new(900, 900).unwrap();
        half.data_mut()[..4].copy_from_slice(&[0, 0, 0, 128]);
        let shot = viewport(&half);
        assert_eq!(&shot[..6], &[127, 127, 127, 255, 255, 255]);
        assert_eq!(shot.len(), WIDTH * HEIGHT * 3);
    }
}
