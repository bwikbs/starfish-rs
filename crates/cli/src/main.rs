//! starfish CLI — `starfish render <input.html> -o <out.png> [--width N]`,
//! `starfish open <input.html>` to show the page in a window, or
//! `starfish bench <input.html>` to time its load and renders, or
//! `starfish serve --cdp PORT` to be driven by DevTools clients (E105-M3), or
//! `starfish ax-tree <input.html>` to print its accessibility tree (E105-M5), or
//! `starfish wpt …` to run Web Platform Tests lists (Epic 97).

mod bench;
mod memory; // E104-M2
mod window;
mod wpt;

use std::process::ExitCode;
use std::time::Duration;

use starfish::doc::{self, error_page, PageDoc};
use starfish::{clipboard, shell};
use starfish_net::{base_url_from_input, DataLoader, LoadError, RouterLoader};
use starfish_paint::{Page, Url};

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
    // E108-M6: layout recurses once per nested box; a page a thousand boxes
    // deep needs more than the main thread's 8 MiB (only what is used is
    // mapped).
    // shortcut: an embedder runs on its own thread; give it the same advice
    // if one meets such pages.
    let args = std::env::args().skip(1).collect();
    let big = std::thread::Builder::new().stack_size(256 << 20).spawn(move || run(args));
    let result = big.map_err(|e| e.to_string()).and_then(|t| t.join().unwrap_or_else(|_| std::process::exit(101)));
    match result {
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
     \x20      starfish serve --cdp PORT [<url|path>] [--width N] [--height N] [same flags as render]\n\
     \x20      starfish ax-tree <url|path> [--width N] [--height N] [same flags as render]\n\
     \x20      starfish wpt <run|report> … (starfish wpt --help)";

fn run(args: Vec<String>) -> Result<(), String> {
    let mut iter = args.into_iter();

    let mut serve = false; // E105-M3
    let mut ax_tree = false; // E105-M5
    let (open, bench) = match iter.next().as_deref() {
        Some("render") => (false, false),
        Some("open") => (true, false),
        Some("bench") => (false, true),
        Some("serve") => {
            serve = true;
            (false, false)
        }
        Some("ax-tree") => {
            ax_tree = true;
            (false, false)
        }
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
    let mut cdp: Option<u16> = None; // E105-M3
    let mut at_seconds: f32 = 0.0;
    let mut prefs = starfish_paint::MediaPrefs::default();

    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "-o" | "--output" if !bench && !serve && !ax_tree => {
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
            "--height" if open || bench || serve || ax_tree => {
                let v = iter
                    .next()
                    .ok_or_else(|| format!("--height needs a value\n{USAGE}"))?;
                height = v.parse().map_err(|_| format!("invalid --height '{v}'"))?;
            }
            "--cdp" if serve => {
                let v = iter.next().unwrap_or_default();
                cdp = Some(v.parse().map_err(|_| format!("invalid --cdp '{v}' (a port)"))?);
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
            "--wpt" => {
                wpt_hosts = true;
                #[cfg(feature = "js")]
                starfish_paint::set_test_rendered(true); // E129-M1
            }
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

    let router = match timeout {
        _ if wpt_hosts => RouterLoader::for_wpt(timeout.unwrap_or(Duration::from_secs(30))),
        Some(t) => RouterLoader::with_timeout(t),
        None => RouterLoader::new(),
    };
    if serve {
        let port = cdp.ok_or_else(|| format!("serve needs --cdp PORT\n{USAGE}"))?;
        #[cfg(not(feature = "cdp"))]
        return Err(format!("no server on port {port}: built without the 'cdp' feature"));
        #[cfg(feature = "cdp")]
        return serve_cdp(port, width, height as u32, prefs, router, input.as_deref());
    }

    let input = input.ok_or_else(|| format!("missing <input.html>\n{USAGE}"))?;
    if !open && !bench && !ax_tree && output.is_none() {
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
    // them). The document fetch is a cache miss, so its original error variant
    // (e.g. UnsupportedScheme) is preserved for the friendly-message mapping.
    // shortcut: a document loaded after the window was resized starts with the
    // initial size and gets `resize` events at its first frame; pass the window's
    // size when a page only looks once.
    // `live` keeps the script context for the window's DOM events; the PNG
    // path stays on the one-shot (byte-identical) script run.
    // How long the last `into_page` took, without the document fetch.
    let load_time = std::cell::Cell::new(Duration::ZERO);
    let window_prefs = starfish_paint::MediaPrefs { height: Some(height as f32), ..prefs }; // E105-M3b
    let load =
        |url: &Url, post: Option<&shell::Post>, live: bool| -> Result<Page<'static>, LoadError> {
            let fetched = doc::fetch(&router, url, post)?;
            let start = std::time::Instant::now();
            let page = fetched.into_page(live, width as f32, if open || wpt_hosts { window_prefs } else { prefs });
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
    if ax_tree {
        // Like a PNG: the page as its scripts leave it.
        let page = load(&base, None, false).map_err(|e| load_error(&base, e))?;
        let tree = page.with_styles(width as f32, |doc, styled| {
            starfish::a11y::Accessibility::new(doc, styled).tree()
        });
        print!("{}", tree.outline());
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
                Page::load_live(&html, url, width as f32, nothing, window_prefs)
            });
            page.set_clipboard(pages.clone());
            Ok(PageDoc { page, at_seconds })
        };
        return window::run(base, width as usize, height, load, clip);
    };
    let page = load(&base, None, false).map_err(|e| load_error(&base, e))?;
    if wpt_hosts {
        at_seconds = page.shown_at(); // E139-M1
    } else {
        page.scroll_x(0.0); // E197-M1: the page is written whole
    }
    let mut pixmap = page.render(width as f32, at_seconds).0;
    // E108-M6: a test shot is the window, where scripts scrolled it to.
    let top = (page.scroll().round() as u32).min(pixmap.height());
    if wpt_hosts && top > 0 {
        let (w, h) = (pixmap.width(), (pixmap.height() - top).min(height as u32).max(1));
        let row = w as usize * 4;
        if let Some(mut shot) = starfish_paint::Pixmap::new(w, h) {
            let from = (top as usize * row).min(pixmap.data().len() - row);
            shot.data_mut().copy_from_slice(&pixmap.data()[from..from + h as usize * row]);
            pixmap = shot;
        }
    }
    pixmap
        .save_png(&output)
        .map_err(|e| format!("writing {output}: {e}"))?;

    println!("wrote {output} ({}x{})", pixmap.width(), pixmap.height());
    Ok(())
}

/// E105-M3: `starfish serve`.
#[cfg(feature = "cdp")]
fn serve_cdp(
    port: u16,
    width: u32,
    height: u32,
    prefs: starfish_paint::MediaPrefs,
    loader: RouterLoader,
    page: Option<&str>,
) -> Result<(), String> {
    let server = starfish_cdp::Server::bind(port).map_err(|e| format!("port {port}: {e}"))?;
    // What launchers look for on the standard error of a browser.
    eprintln!("DevTools listening on {}", server.endpoint());
    let settings = starfish::Settings { width, height, prefs, loader, ..Default::default() };
    server.run(settings, page.unwrap_or("about:blank"));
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
