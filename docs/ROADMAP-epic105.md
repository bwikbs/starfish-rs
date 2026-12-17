# Roadmap — Epic 105: embedding and automation

Tracking issue #2, epic issue #11. Runs after Epic 104. Goal: a program can
use the engine as a library, and a tool can drive it from outside: one
facade crate, a Chrome DevTools Protocol (CDP) server on top of it, and
WPT's testdriver and an accessibility tree on top of those.

## Where it stands

- The browsing state (navigation, history, scroll, focus, keys, mouse,
  selection, popups) is `Shell` in the `starfish` program (`cli/src/shell.rs`).
  It is already a state machine without a window (`Input` in, `Output` out),
  but a library cannot reach it. `starfish_paint::Page` is public and knows
  one document only.
- Nothing outside a page can run a script in it, and console messages go to
  stdout / stderr only.
- WPT tests that load `testdriver.js` cannot pass: nothing answers it.

## Design

- **`crates/engine`** (package `starfish-engine`, library `starfish`): the
  shell modules move here unchanged; `starfish-cli` keeps the window, the
  command line, `bench` and the WPT runner. New on top: `WebView`, one tab
  without a window.

  ```rust
  let mut view = WebView::new(Settings::default());
  view.load_url("https://example.com/")?;
  view.click(40.0, 60.0);
  view.advance(Duration::from_millis(500));
  let title = view.evaluate("document.title")?;
  view.screenshot().save_png("out.png")?;
  for event in view.take_events() { … }
  ```

  Single-threaded, like the engine (`Page` is not `Send`): the embedder calls
  `frame` / `advance` when it wants time to pass. Events are polled
  (`take_events`), not called back, so no closure holds the view.
- **Script access** (`js/src/inspect.rs`): `ScriptSession::evaluate`,
  `call_function_on`, `get_properties` over a table of remote objects that keeps
  what it hands out alive until released. `Page` and `WebView` forward it. A page
  without scripts gets its context on the first call.
- **C ABI** (`crates/capi`): opaque `SfView*`, the subset of `WebView` an
  embedder in C needs. The header is written by hand and checked by a test
  that compiles and runs a C program against it: `cbindgen` would be a new
  dependency for about twenty functions.
- **CDP** (`crates/cdp`): `starfish serve [--cdp PORT]`. HTTP discovery
  (`/json/version`, `/json/list`) and WebSocket (`tungstenite`, already a
  dependency) on loopback only; a WebSocket upgrade with an `Origin` header is
  refused, so a web page cannot drive the engine. Socket threads only move
  text; every view lives on the main thread.
  Unknown methods answer with an error (-32601), as Chrome does. (The C++
  server answers them with an empty success; a client then believes something
  happened.)
- **testdriver**: the WPT child process runs a testdriver test in a `WebView` in
  real time and answers its requests with real input, through
  our `testdriver-vendor.js`. The plan said "via CDP"; the same input
  path without a socket in between is less to fail.
- **Accessibility** (`crates/engine/src/a11y.rs`): roles from HTML-AAM / ARIA,
  names by accname 1.2; `starfish ax-tree <page>` and
  `Accessibility.getFullAXTree`.

## Milestones

| Milestone | Scope | Files | Done-when | Status |
|-----------|-------|-------|-----------|--------|
| **E105-M1** | Plan; the `starfish` library crate with the shell moved into it; `WebView` skeleton (`load_url`, `load_html`, `frame`, `screenshot`). | `crates/engine/`, `cli/src/{main,window}.rs` | `examples/embed.rs` builds and runs; `starfish open` unchanged | ✅ |
| **E105-M2** | The embedding API: events, input helpers, history, `evaluate`; rustdoc; C ABI. | `engine/src/webview.rs`, `js/src/inspect.rs`, `paint/src/lib.rs`, `crates/capi/` | three examples run as tests; a C program compiled against the header passes | ✅ |
| **E105-M3** | CDP server: Target, Page, Runtime, DOM, Input, Emulation, Network (the part clients need to connect). | `crates/cdp/`, `cli/src/main.rs` | round-trip test with a WebSocket client; Puppeteer connects, navigates, evaluates, clicks, takes a screenshot | ✅ |
| **E105-M3b** | The live viewport (found with Puppeteer: scripts of a live page know nothing of the window). `innerWidth`/`innerHeight`, `screen`, `visualViewport`, scroll position, `scrollTo`, `scrollIntoView`, `resize` / `scroll` events, live `matchMedia`, observers after the load, `vh` of the real height; `document.open/write/close`; exceptions in timers are reported. | `js/src/dom/view.{rs,js}` (new), `js/src/dom/{observer,geometry,media}.rs`, `engine/src/shell.rs`, `paint/src/lib.rs` | Puppeteer script passes whole; `render` output unchanged for pages that ask for none of it | ✅ |
| **E105-M3c** | Playwright (found by trying it): `Browser.setDownloadBehavior`; scripts measure text with the page's fonts (it was half the font size per character, so clicks could miss); `visibility`, `cursor`, `position`, … in `getComputedStyle`; `measureText`. | `cdp/src/browser.rs`, `paint/src/lib.rs`, `js/src/dom/{geometry,computed,canvas}.rs` | Playwright connects, fills, clicks, follows a link, takes a screenshot | ✅ |
| **E105-M4** | WPT testdriver: `click`, `send_keys`, `action_sequence`, … | `cli/src/wpt/testdriver.rs`, `tools/wpt/testdriver-vendor.js`, `tests/wpt/lists/testdriver/` | pass count recorded (185 / 1,317) | ✅ |
| **E105-M5** | Accessibility tree. | `engine/src/a11y.rs`, `cdp`, `cli/src/main.rs` | name computation tests (WPT 40 / 42) | ✅ |
| **E105-M6** | Integration: README "Embedding", `docs/PARITY.md`, `docs/WPT.md`, `docs/HANDOFF.md`. | docs | no regression but the five tests `docs/WPT.md` names; WPT 57.8 → 59.0 % | ✅ |

Order: one after the other (M2's `evaluate` is under M3 and M4).

## Non-goals

A JavaScript debugger, profiler or network interception over CDP; several
threads per view; a stable API (the crate version stays 0.0.0); language
bindings other than C.

Common done-when (every milestone): `cargo test --workspace` passes with no
warnings, also with `--no-default-features`; the CI Clippy command passes;
`tests/golden/demo.png` byte-identical; window smoke test exits 124; release
`bench` not slower; no WPT regression.

C++ reference (`bfb7295`), read for behaviour only: `docs/CDP.md`,
`docs/CDP_DOMAINS.md`, `code2spec/functional-requirements/embedding-api-fr.md`.
