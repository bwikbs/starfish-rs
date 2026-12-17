//! starfish CLI — `starfish render <input.html> -o <out.png> [--width N]`,
//! `starfish open <input.html>` to show the page in a window, or
//! `starfish bench <input.html>` to time its load and renders, or
//! `starfish wpt …` to run Web Platform Tests lists (Epic 97).

mod bench;
mod memory; // E104-M2
mod clipboard; // E101-M3
mod select; // E101-M2
mod shell;
mod window;
mod wpt;

use std::ops::Range;
use std::process::ExitCode;
use std::time::Duration;

use starfish_net::{
    base_url_from_input, CachingLoader, DataLoader, LoadError, ResourceLoader, RouterLoader,
};
use starfish_paint::SelectOption; // E101-M5
use starfish_paint::{
    CaretMove, HostRequest, Interaction, NodeId, Page, PageInfo, Pixmap, Submission, Url,
};

/// E104-M4: hand out every block of 4 MB or more as its own mapping. A page's
/// pixmaps and its raster layers are that large, all the size of the page;
/// mapped, only the rows drawn into take memory, and all of it goes back
/// when the pixmap is dropped. By default glibc raises this limit to the
/// largest block freed so far and then serves them, zeroed by hand, from a heap
/// that keeps its size (rust-lang.org: peak 156 MB instead of 96).
// shortcut: glibc only, and only this program: an embedder of `starfish-paint`
// sets its own allocator up; make the layers the size of what is drawn if
// one cannot (it changes the rounding of coordinates, so the pixels too).
#[cfg(all(target_os = "linux", target_env = "gnu"))]
fn map_large_blocks() {
    extern "C" {
        fn mallopt(param: std::ffi::c_int, value: std::ffi::c_int) -> std::ffi::c_int;
    }
    const M_MMAP_THRESHOLD: std::ffi::c_int = -3; // <malloc.h>
    // SAFETY: the C signature; called before any other thread exists. A
    // refusal (0) leaves the default behaviour.
    unsafe { mallopt(M_MMAP_THRESHOLD, 4 << 20) };
}

fn main() -> ExitCode {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    map_large_blocks();
    match run(std::env::args().skip(1).collect()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("starfish: {e}");
            ExitCode::FAILURE
        }
    }
}

const USAGE: &str =
    "usage: starfish render <url|path> -o <out.png> [--width N] [--timeout S] [--at SECONDS] \
     [--color-scheme light|dark] [--reduced-motion] [--pointer fine|coarse|none]\n\
     \x20      starfish open <url|path> [--width N] [--height N] [same flags as render]\n\
     \x20      starfish bench <url|path> [--frames N] [--memory] [--width N] [--height N] [same flags as render]\n\
     \x20      starfish wpt <run|report> … (starfish wpt --help)";

fn run(args: Vec<String>) -> Result<(), String> {
    let mut iter = args.into_iter();

    let (open, bench) = match iter.next().as_deref() {
        Some("render") => (false, false),
        Some("open") => (true, false),
        Some("bench") => (false, true),
        Some("wpt") => return wpt::run(iter.collect()),
        Some(other) => return Err(format!("unknown command '{other}'\n{USAGE}")),
        None => return Err(format!("missing command\n{USAGE}")),
    };

    let mut input: Option<String> = None;
    let mut output: Option<String> = None;
    let mut width: u32 = 800;
    let mut height: usize = 600;
    let mut frames: usize = 20;
    let mut memory = false; // E104-M2
    let mut timeout: Option<Duration> = None;
    let mut wpt_hosts = false;
    let mut at_seconds: f32 = 0.0;
    let mut prefs = starfish_paint::MediaPrefs::default();

    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "-o" | "--output" if !bench => {
                output = Some(
                    iter.next()
                        .ok_or_else(|| format!("{arg} needs a value\n{USAGE}"))?,
                );
            }
            "--width" => {
                let v = iter
                    .next()
                    .ok_or_else(|| format!("--width needs a value\n{USAGE}"))?;
                width = v.parse().map_err(|_| format!("invalid --width '{v}'"))?;
            }
            "--height" if open || bench => {
                let v = iter
                    .next()
                    .ok_or_else(|| format!("--height needs a value\n{USAGE}"))?;
                height = v.parse().map_err(|_| format!("invalid --height '{v}'"))?;
            }
            "--memory" if bench => memory = true, // E104-M2
            "--frames" if bench => {
                let v = iter
                    .next()
                    .ok_or_else(|| format!("--frames needs a value\n{USAGE}"))?;
                // The first render is reported apart, so 2 leaves one sample.
                frames = v
                    .parse()
                    .ok()
                    .filter(|&n| n >= 2)
                    .ok_or_else(|| format!("invalid --frames '{v}' (at least 2)"))?;
            }
            "--timeout" => {
                let v = iter
                    .next()
                    .ok_or_else(|| format!("--timeout needs a value\n{USAGE}"))?;
                let secs: u64 = v.parse().map_err(|_| format!("invalid --timeout '{v}'"))?;
                timeout = Some(Duration::from_secs(secs));
            }
            "--at" => {
                let v = iter
                    .next()
                    .ok_or_else(|| format!("--at needs a value\n{USAGE}"))?;
                at_seconds = v.parse().map_err(|_| format!("invalid --at '{v}'"))?;
            }
            // E27-M2: @media user-preference flags.
            "--color-scheme" => {
                let v = iter
                    .next()
                    .ok_or_else(|| format!("--color-scheme needs a value\n{USAGE}"))?;
                prefs.color_scheme = match v.as_str() {
                    "light" => starfish_paint::ColorScheme::Light,
                    "dark" => starfish_paint::ColorScheme::Dark,
                    _ => return Err(format!("invalid --color-scheme '{v}' (light|dark)")),
                };
            }
            // E97-M1: WPT runs — test hosts resolve to 127.0.0.1.
            "--wpt" => wpt_hosts = true,
            "--reduced-motion" => {
                prefs.reduced_motion = true;
            }
            "--dpr" => {
                let v = iter
                    .next()
                    .ok_or_else(|| format!("--dpr needs a value\n{USAGE}"))?;
                prefs.dpr = v.parse().map_err(|_| format!("invalid --dpr '{v}'"))?;
            }
            "--pointer" => {
                let v = iter
                    .next()
                    .ok_or_else(|| format!("--pointer needs a value\n{USAGE}"))?;
                prefs.pointer = match v.as_str() {
                    "fine" => starfish_paint::PointerKind::Fine,
                    "coarse" => starfish_paint::PointerKind::Coarse,
                    "none" => starfish_paint::PointerKind::None,
                    _ => return Err(format!("invalid --pointer '{v}' (fine|coarse|none)")),
                };
            }
            flag if flag.starts_with('-') => {
                return Err(format!("unknown flag '{flag}'\n{USAGE}"));
            }
            positional => {
                if input.is_some() {
                    return Err(format!("unexpected argument '{positional}'\n{USAGE}"));
                }
                input = Some(positional.to_string());
            }
        }
    }

    let input = input.ok_or_else(|| format!("missing <input.html>\n{USAGE}"))?;
    if !open && !bench && output.is_none() {
        return Err(format!("missing -o <out.png>\n{USAGE}"));
    }

    // A path or a `file://`/`http(s)://` URL → the document's base URL. Relative
    // `<link href>`/`<img src>` later resolve against this.
    // `page.html#sec`: the fragment is not part of the path (unless a file
    // really is named that).
    let (path, fragment) = match input.split_once('#') {
        Some((p, f)) if !std::path::Path::new(&input).exists() => (p, Some(f)),
        _ => (input.as_str(), None),
    };
    let mut base = base_url_from_input(path).map_err(|e| format!("bad input '{input}': {e}"))?;
    if fragment.is_some() {
        base.set_fragment(fragment);
    }

    // Fetch + load one document (parse, scripts, sheets, fonts — once; the shell
    // then re-renders the `Page` per resize/animation frame without redoing
    // them). One router serves the whole session, so its HTTP agent (and the
    // cookies it keeps) survives navigation; each document gets its own
    // cache: the router handles file:// and http(s):// for the document AND
    // its resources, the cache dedupes fetches by URL across re-renders, and a
    // reload (a fresh `load`) really re-fetches. The document fetch is a cache
    // miss, so its original error variant (e.g. UnsupportedScheme) is
    // preserved for the friendly-message mapping.
    // shortcut: scripts see the initial `--width`, not later window sizes;
    // re-run/notify them when `resize` events exist.
    // `live` keeps the script context for the window's DOM events; the PNG
    // path stays on the one-shot (byte-identical) script run.
    // How long the last `Page::load*` took, without the document fetch.
    let load_time = std::cell::Cell::new(Duration::ZERO);
    let router = match timeout {
        _ if wpt_hosts => RouterLoader::for_wpt(timeout.unwrap_or(Duration::from_secs(30))),
        Some(t) => RouterLoader::with_timeout(t),
        None => RouterLoader::new(),
    };
    let load =
        |url: &Url, post: Option<&shell::Post>, live: bool| -> Result<Page<'static>, LoadError> {
            let loader = CachingLoader::new(router.clone());
            let res = match post {
                Some((content_type, body)) => loader.post(url, content_type, body),
                None => loader.fetch(url),
            }?;
            // Resolve relative sub-resources against the final (post-redirect)
            // URL so a 302 doesn't drop the page's relative CSS/images.
            let base = res.final_url.as_ref().unwrap_or(url);
            // E98-M2: BOM / Content-Type charset / `<meta charset>` sniffing.
            let (html, enc) = starfish_net::decode_html(&res.bytes, res.content_type.as_deref());
            let w = width as f32;
            let start = std::time::Instant::now();
            let page = if live {
                let rc = std::rc::Rc::new(loader);
                Page::load_live_encoded(&html, enc, &res.headers, base, w, rc, prefs)
            } else {
                Page::load_encoded(&html, enc, &res.headers, base, w, loader, prefs)
            };
            load_time.set(start.elapsed());
            Ok(page)
        };
    if bench {
        let page = load(&base, None, true).map_err(|e| load_error(&base, e))?;
        bench::run(
            page,
            load_time.get(),
            width as f32,
            height,
            at_seconds,
            frames,
            memory, // E104-M2
        );
        return Ok(());
    }
    let Some(output) = output else {
        // E101-M3: one clipboard for the shell's Ctrl+C / V and for every
        // page's `navigator.clipboard`.
        let clip = clipboard::system();
        let pages = clip.clone();
        let load = |url: &Url, post: Option<&shell::Post>| {
            // A failed load is a page too: F5 retries it, Back leaves it.
            let mut page = load(url, post, true).unwrap_or_else(|e| {
                let html = error_page(url, &e.to_string());
                let nothing = std::rc::Rc::new(DataLoader);
                Page::load_live(&html, url, width as f32, nothing, prefs)
            });
            page.set_clipboard(pages.clone());
            Ok(WindowDoc { page, at_seconds })
        };
        return window::run(base, width as usize, height, load, clip);
    };
    let pixmap = load(&base, None, false)
        .map_err(|e| load_error(&base, e))?
        .render(width as f32, at_seconds)
        .0;
    pixmap
        .save_png(&output)
        .map_err(|e| format!("writing {output}: {e}"))?;

    println!("wrote {output} ({}x{})", pixmap.width(), pixmap.height());
    Ok(())
}

/// Why `url` failed to load, for `render` / `bench` to exit with.
fn load_error(url: &Url, e: LoadError) -> String {
    match e {
        LoadError::UnsupportedScheme(s) => {
            format!("{s}:// URLs are not supported (use file/http/https)")
        }
        e => format!("fetching {url}: {e}"),
    }
}

/// The page the window shows for `url` when it failed to load: the URL and
/// the `reason`, an untrusted certificate called out as such.
fn error_page(url: &Url, reason: &str) -> String {
    let esc = |s: &str| {
        s.replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
    };
    let host = esc(url.host_str().unwrap_or(url.as_str()));
    // rustls words every certificate it refuses this way.
    let cert = if reason.contains("invalid peer certificate") {
        "<p><b>The site's certificate is not trusted.</b>"
    } else {
        ""
    };
    format!(
        "<!DOCTYPE html><title>Can't open {host}</title><h1>Can't open {host}</h1>{cert}\
         <p>{}<p>{}",
        esc(url.as_str()),
        esc(reason)
    )
}

/// A loaded page as the window shell sees it; `at_seconds` (`--at`) offsets
/// its animation clock.
struct WindowDoc {
    page: Page<'static>,
    at_seconds: f32,
}

impl shell::Doc for WindowDoc {
    // E96-M3: the window rasterises only the rows it shows (and a margin).
    fn render(&self, width: f32, seconds: f32, rows: Range<u32>) -> (Pixmap, PageInfo) {
        self.page
            .render_rows(width, self.at_seconds + seconds, Some(rows))
    }
    fn render_changed(
        &self,
        width: f32,
        seconds: f32,
        rows: Range<u32>,
    ) -> Option<(Pixmap, PageInfo)> {
        let at = self.at_seconds + seconds;
        self.page.render_changed_rows(width, at, Some(rows))
    }
    // E103-M5
    fn render_changed_into(
        &self,
        width: f32,
        seconds: f32,
        rows: Range<u32>,
        have: &mut Pixmap,
    ) -> Option<PageInfo> {
        let at = self.at_seconds + seconds;
        self.page.render_changed_into(width, at, Some(rows), have)
    }
    fn raster(&self, rows: Range<u32>) -> Option<Pixmap> {
        self.page.raster_rows(rows)
    }
    fn set_interaction(&mut self, i: Interaction) -> bool {
        self.page.set_interaction(i)
    }
    fn focusable_ancestor(&self, node: NodeId) -> Option<NodeId> {
        self.page.focusable_ancestor(node)
    }
    fn fragment_target(&self, fragment: &str) -> Option<NodeId> {
        self.page.fragment_target(fragment)
    }
    fn next_focusable(&self, current: Option<NodeId>, reverse: bool) -> Option<NodeId> {
        self.page.next_focusable(current, reverse)
    }
    fn event_with(&mut self, node: NodeId, ty: &str, init: &[(&str, &str)]) -> (bool, bool) {
        self.page.dispatch_event_with(node, ty, init)
    }
    fn activation_target(&self, node: NodeId) -> Option<NodeId> {
        self.page.activation_target(node)
    }
    fn text_control(&self, node: NodeId) -> Option<bool> {
        self.page.text_control(node)
    }
    fn activate(&mut self, node: NodeId) -> bool {
        self.page.activate(node)
    }
    fn insert_text(&mut self, node: NodeId, text: &str) -> bool {
        self.page.insert_text(node, text)
    }
    fn delete_backward(&mut self, node: NodeId) -> bool {
        self.page.delete_backward(node)
    }
    fn delete_forward(&mut self, node: NodeId) -> bool {
        self.page.delete_forward(node)
    }
    fn move_caret(&mut self, node: NodeId, to: CaretMove) -> bool {
        self.page.move_caret(node, to)
    }
    // E101-M4
    fn editing_host(&self, node: NodeId) -> bool {
        self.page.editing_host(node)
    }
    fn insert_paragraph(&mut self, node: NodeId, line_break: bool) -> bool {
        self.page.insert_paragraph(node, line_break)
    }
    fn place_caret(&mut self, node: NodeId, page: (f32, f32)) -> bool {
        self.page.place_caret(node, page)
    }
    fn advance(&mut self, seconds: f32) -> bool {
        self.page.advance(seconds)
    }
    fn take_requests(&mut self) -> Vec<HostRequest> {
        self.page.take_requests()
    }
    fn form_request(&self, node: NodeId) -> Option<Submission> {
        self.page.form_request(node)
    }
    fn traverse(&mut self, url: &Url, id: Option<u32>) -> (bool, bool) {
        self.page.traverse(url, id)
    }
    fn mouse(&mut self, node: NodeId, ty: &str, client: (f32, f32), scroll_y: f32) -> (bool, bool) {
        self.page.dispatch_mouse(node, ty, client, scroll_y)
    }
    fn scroll_by(&mut self, node: NodeId, dx: f32, dy: f32) -> bool {
        self.page.scroll_by(node, dx, dy)
    }
    fn navigate_frame(&mut self, node: NodeId, to: &Submission) -> bool {
        self.page.navigate_frame(node, to) // E99-M5
    }
    // E101-M5
    fn select_options(&self, node: NodeId) -> Option<Vec<SelectOption>> {
        self.page.select_options(node)
    }
    fn choose_option(&mut self, node: NodeId, row: usize) -> bool {
        self.page.choose_option(node, row)
    }
    fn option_list(&self, rows: &[SelectOption], width: f32) -> Option<Pixmap> {
        Some(shell::popup::render_list(rows, width))
    }
    // E101-M3
    fn extend_caret(&mut self, node: NodeId, to: CaretMove) -> bool {
        self.page.extend_caret(node, to)
    }
    fn select_all(&mut self, focus: Option<NodeId>) -> bool {
        self.page.select_all(focus)
    }
    fn copy_text(&self, focus: Option<NodeId>) -> String {
        self.page.copy_text(focus)
    }
    fn clipboard_event(
        &mut self,
        node: Option<NodeId>,
        ty: &str,
        text: &str,
    ) -> (bool, Option<String>, bool) {
        self.page.clipboard_event(node, ty, text)
    }
    // E101-M2: the document selection.
    fn position_at(&self, page: (f32, f32)) -> Option<starfish_paint::Position> {
        self.page.position_at(page)
    }
    fn selection(&self) -> Option<starfish_paint::DocSelection> {
        self.page.selection()
    }
    fn select(&mut self, selection: Option<starfish_paint::DocSelection>) -> bool {
        self.page.select(selection)
    }
    fn word_at(&self, at: starfish_paint::Position) -> Option<starfish_paint::DocSelection> {
        self.page.word_at(at)
    }
    fn block_at(&self, at: starfish_paint::Position) -> Option<starfish_paint::DocSelection> {
        self.page.block_at(at)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn error_page_names_the_url_and_reason_escaped() {
        let url = Url::parse("https://a.test/x?q=1&r=<b>").unwrap();
        let html = error_page(&url, "HTTP 404 for <x> & y");
        assert!(html.contains("<title>Can't open a.test</title>"));
        assert!(html.contains("<p>https://a.test/x?q=1&amp;r=%3Cb%3E<p>"));
        assert!(html.contains("HTTP 404 for &lt;x&gt; &amp; y"));
        assert!(!html.contains("certificate"));
        // A file has no host: its URL is the title.
        let file = Url::parse("file:///tmp/a&b.html").unwrap();
        assert!(
            error_page(&file, "x").contains("<title>Can't open file:///tmp/a&amp;b.html</title>")
        );
        let reason = "network error: io: invalid peer certificate: certificate expired";
        let html = error_page(&url, reason);
        assert!(html.contains("certificate is not trusted"));
        assert!(html.contains(reason));
    }
}
