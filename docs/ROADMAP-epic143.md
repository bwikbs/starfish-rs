# Roadmap — Epic 143: HTML elements and their DOM interfaces

Runs after Epic 138, beside Epics 139 to 142 and 144. Pages could not write a
new key to `dataset`, read `form.email` or `select[0]`, call `video.play()`, or
follow a `javascript:` link. `async` and `defer` scripts ran in document order,
and the scripts of the parser fired no `load` or `error`.

## Where it stands

The failing tests of `html/semantics`, `html/dom` and `html/infrastructure` in
the lists: 179 testharness files (232 subtests passed in them) and 29 reftests at
the baseline. Now 122 of the files pass (444 subtests) and 9 of the reftests; no
test that passed is lost.

| Cause | Tests | Count |
|---|---|---|
| members of elements, `NodeList`, `dataset`, `<details>` toggles (M1) | `the-table-element/*`, `rowIndex`, `title.text-03`, `*-stringifier`, `getElementsByName-*`, `toggleEvent`, `the-lang-attribute-004`, `-006`, `input-width`, … | 24 |
| no media elements and text tracks for scripts (M2) | `media-elements/interfaces/*`, `track/*`, `*volume*`, `event_loadstart*` | 52 |
| form entry list, `target`, `:disabled` options (M3) | `dirname-*`, `url-encoded`, `option-*`, `pseudo-classes/disabled` | 9 |
| a canvas gave foreign pixels away (M4) | `the-canvas-element/security.*` | 14 |
| `async`, `defer`, script events (M5) | `async_003`, `async_005`, `execution-timing/085`, `110`, `137` | 5 |
| `javascript:` URLs, base URL and moves of frames (M6) | `iframe_javascript_url*`, `base_srcdoc`, `move_iframe_in_dom_*`, … | 18 + 1 reftest |
| list owners, `type` of a sheet, CR in a placeholder (M7) | `grouping-li-*`, `reversed-1d`, `link-type-attribute`, … | 8 reftests |

## Design

- **M1** (`js/src/dom/html.js`): `dataset` is a proxy over the `data-*`
  attributes (it was a snapshot, `dataset.rs`). `below(interface, get)` puts a
  proxy between `HTMLFormElement` / `HTMLSelectElement` and `HTMLElement`, so
  named and indexed members cost nothing for the members an element has.
  `collection(list, 'NodeList')` also makes `labels`, `getElementsByName()` and
  a `RadioNodeList`. An open `<details>` closes the others with its name;
  `resource.rs` tells `html.js` of the ones that come into a tree. An
  `<input type=image>` is laid out, painted and loaded as an image.
- **M2** (`media.js`, `media.rs`): the engine decodes no audio or video. So the
  resource selection algorithm runs and ends as for a format a browser does not
  know: `loadstart`, then `error` with code 4, and `play()` rejects. Nothing is
  fetched. Text tracks are complete but for the clock: a WebVTT parser, cue
  lists, modes, loads with the media element's CORS mode.
- **M3**: `starfish_layout::form_entries` is the one entry list, for a
  submission and for `FormData`; `starfish_net::submission` encodes it, now also
  as `multipart/form-data` and `text/plain`. `frames::submit` and
  `frames::open_in` send a script's submission or link to the frame its
  `target` names. An image button sends its `.x` and `.y`.
- **M4**, reworked in **M10** (`canvas.rs`, `resource::drawn`,
  `Document::canvas_taint`): a canvas or pattern that got an image of another
  origin, also after a redirect, is not readable. The Rust native that records a
  `drawImage` takes the file of the image there and then
  (`dom::CanvasImage`), decides from that response, and paint decodes those same
  bytes, not the URL again. With `crossorigin` they come from a request without
  cookies (or with, for `use-credentials`) that every server on the way has to
  agree to (`starfish_net::fetch::load`, Epic 145); all images and canvases of a
  document that ask so for a URL share that request. No script runs between the look at a
  source and the record of the drawing. The
  flag is kept with the canvas in the document and passes on to the canvases it
  was drawn on; `getImageData`, `toDataURL` and `toBlob` of any realm ask it.
- **M5** (`collect.rs`, `lib.rs`): the scripts the parser waits for, then the
  `async` ones, then the `defer` ones; a microtask checkpoint and a `load` or
  `error` event after each. An SVG `<script>` loads its `href`. A script whose
  type did not run can start later.
- **M6** (`frames.rs`): a `javascript:` URL runs in the document the frame
  shows; a string it gives is the next document. In the top window the shell
  passes it to the page (`Doc::run_url`). `DomState::fallback_base` is the base
  URL of an `about:` document. An `<iframe>` that is moved loads again.
- **M9** (`net/src/csp.rs` `Asker`, `frames.rs`, `paint/src/frames.rs`): a
  navigation request — `Load`, `HostRequest::Navigate`, `Submission`, the links in
  `PageInfo`, the shell's `navigate` — carries the document that asked, as it was
  then: its origin and its policies. A `javascript:` URL runs only if that origin
  is the one of the document now in the target, scripts are allowed there, and the
  asking document's own policy lets inline code run; without an asking document
  (the address bar) it does not. `may_navigate`: a frame navigates itself, the
  frames in it, the window unless its sandbox forbids it, and others only when
  they are in a document of its origin and it is not sandboxed. A timer, a task
  or an event of a frame, with its microtasks, runs as the frame's own. A document
  without a response of its own (`srcdoc`, `about:blank`, the string of a `javascript:`
  URL) has the policies of the one it is from.
- **M11** (`media.rs`, `form.rs`, `frames.rs`): `media-src` alone governs text
  tracks, for each URL on the way. WebVTT files are read in Rust, each line once; the multipart boundary is random;
  a frame whose scripts load it again as it loads gets the same document 20 times
  at most.
- **M7** (`layout/src/boxtree.rs`, `paint/src/lib.rs`): the number of an item is
  its place in the nearest `<ol>`, `<ul>` or `<menu>`.

## Milestones

| # | What | Files | Check | Status |
|---|---|---|---|---|
| **E143-M1** | Element members; `dataset`; named form members; `<details name>`; image buttons. | `js/src/dom/{html.js,resource,custom_elements,members}.rs`, `style/src/matching.rs` | `tests/e143_html.rs` | ✅ |
| **E143-M2** | Media elements and text tracks for scripts. | `js/src/dom/media.{js,rs}` | `media-elements/*` | ✅ |
| **E143-M3** | One form entry list; encodings; `target`; disabled options. | `layout/src/form.rs`, `net/src/form.rs`, `js/src/frames.rs`, `dom/src/lib.rs` | `dirname-*`, `url-encoded` | ✅ |
| **E143-M4** | Origin-clean canvases. | `js/src/dom/{canvas,resource}.rs`, `canvas.js` | `security.*` | ✅ |
| **E143-M5** | Order and events of scripts; SVG `href`. | `js/src/{collect,lib}.rs`, `js/src/dom/script.rs` | `execution-timing/*` | ✅ |
| **E143-M6** | `javascript:` URLs; frames: base URL, moves, image documents. | `js/src/frames.rs`, `engine/src/shell.rs`, `paint/src/{lib,frames}.rs` | `iframe_javascript_url*` | ✅ |
| **E143-M7** | List owners; `<link type>`; CR in a placeholder. | `layout/src/boxtree.rs`, `paint/src/{lib,display}.rs` | `grouping-li-*` | ✅ |
| **E143-M8** | Integration. | docs | | |
| **E143-M9** | Who asked for a navigation; which targets it may have; inherited policies. | `net/src/csp.rs`, `js/src/frames.{rs,js}`, `paint/src/{lib,frames}.rs`, `engine/src/shell.rs` | `e143_m9_tests` (engine), `tests/e102_security.rs` (paint) | ✅ |
| **E143-M10** | A canvas's origin-clean flag in the document, with the drawn bytes. | `dom/src/lib.rs`, `js/src/dom/{canvas,resource}.rs`, `paint/src/{raster,image_store}.rs` | `tests/e102_security.rs` | ✅ |
| **E143-M11** | `media-src`; input and frames that took for ever. | `js/src/dom/media.{js,rs}`, `net/src/form.rs`, `js/src/frames.rs` | `tests/e102_security.rs` | ✅ |

## Left

- **ES modules** (`<script type=module>`, `import()`): `module/charset-*`,
  `summary-untrusted-key-event`. They need a module loader in the engine and are
  an epic of their own; many sites built with a bundler load nothing without it.
- **Popover**: `showPopover()` sets a flag only. Events, `popovertarget`, light
  dismiss and the top layer are missing (`popover-and-svg`).
- The loader is synchronous and the document is parsed before its first script
  runs, so no script overtakes a slower one and a script sees the elements after
  it: `async_004`, `async_006`, `execution-timing/052`, `082`, `086`, `088`,
  `107-*`, `111`, `112`, `125`.
- Media that plays: `event_canplay*`, `event_play*`, `event_timeupdate`,
  `autoplay-with-broken-track`, the cue rendering reftests.
- CORS over redirects in `fetch`, which tracks use: `track/cors/020`, `021`,
  `023`, `024`, `026`, `031`, `034`. That is Epic 144's code.
- Image maps in `elementFromPoint` (`area-coords`), scroll offsets inside a text
  control (`selection`), the document encoding in URL queries
  (`iframe-src-encoding`, `query-encoding/*`), the `Content-Language` header
  (`the-lang-attribute-003`), `load` of `<style>`, MIME types of sheets.
- Frames: `document.domain`, history inside a frame, `parent` of a removed
  frame, the synchronous first `load`, permissions and fullscreen.
- Reftests: `<embed>` that represents nothing, the customizable `<select>`,
  lazy images, a modal dialog with `display: contents`.
