# Roadmap — Epic 145: what a page may ask of the network, decided in one place

Runs after Epic 144, beside Epics 143 and 146 to 149. A browser has a network
process that applies the rules of the Fetch standard for its pages. Here one Rust
function does, for all that loads something; the scripts that build `fetch`,
`XMLHttpRequest` and the like only shape objects.

## What is guaranteed now

Whatever a page does to its realm:

- It sends no forbidden header and no forbidden method, and nothing another
  origin has to be asked for first without asking.
- An answer it may not read does not enter its realm: not the status, the headers
  or the body. `Set-Cookie` never does. A failed request says only that it failed.
- Each redirect is a request of its own for CORS, credentials, the referrer, the
  policy of the page and mixed content.
- Its origin is the one it got when it was made: opaque when it is sandboxed.
- What it runs later is its own: a message has the origin and the window of who sent it,
  and an error or a rejection is told in the window it happened in.
- Its window is read by its own origin only, for as long as anyone has it: also when
  its frame was removed, moved or shows another document.

## Where it stands

The testharness lists of the area: 751 tests, 656 passed at the baseline, 677 do
now (3198 → 3233 subtests). 1137 more tests of the same directories, which these
lists leave out, were run with both binaries: 513 → 569 (4786 → 5323 subtests).

| Cause | Tests that pass now | In the lists | Outside |
|---|---|---|---|
| requests of scripts: each redirect, CORS, credentials, referrer, integrity (M1) | `cors-redirect*`, `redirect-*`, `access-control-and-redirects*`, `integrity.sub.any`, `connect-src-*-redirect-to-blocked` | 7 | 40 |
| streams, sockets, workers, frames (M2) | `connect-src-{eventsource,websocket}-blocked`, `child-src-*`, `frame-src-blocked`, `worker-src/*`, `workers/*Nosniff*` | 11 | 8 |
| elements (M3) | `nosniff/stylesheet`, `mixed-content/*-tag`, `subresource-integrity`, `img-src-redirect` | 3 | 3 |
| errors of other origins (M4) | `*-error-cross-origin`, `*-error-same-origin*`, `Worker_ErrorEvent_lineno` | 0 | 7 |

`redirect-count` and `x-frame-options/multiple` run into the time limit when the
machine is busy, with both binaries.
Six tests of `referrer-policy/gen/top.meta/` (`fetch` and `xhr`, unset or a
default) have one subtest less (3 → 2 of 12). They compute what they expect
with the setters of `URL`, which are missing, and that wrong value was sent.

## Design

- **M1** (`net/src/fetch.rs`, new): `fetch` runs one request for a `Client` (the
  origin and the URL of the document or worker) and gives a filtered response.
  `Flow` holds the rules of one hop: `enter` (policy, mixed content, ports, mode),
  `cookies`, `origin`, `check` (CORS), `follow` (redirects, the tainted origin).
  Every hop is sent with `Redirect::Manual`. The policy is asked through a closure,
  so the script side can fire `securitypolicyviolation`. `fetch.js` hands over what
  the page said and wraps what comes back. The client comes from `frames::client`,
  which reads the origin the realm was made with. What a server agreed to in a preflight is
  kept for that origin, URL and credentials mode as long as it said (5 seconds unless it
  did, two hours at most), and forgotten when a request to the URL fails.
- **M2**: the `EventSource` thread uses `Flow` as well. A `WebSocket` asks
  `Flow::enter` and sends the origin of its client. Both send the cookies a
  request from their page would carry (`ResourceLoader::cookies_from`), so
  SameSite holds. A worker has the policies of its response, a `blob:` or `data:`
  one those of its creator; `srcdoc` and `about:blank` frames have their
  creator's as well. `worker-src` and `frame-src` are directives now. A sandboxed
  document has no cookies, its `blob:` URLs are of an opaque origin, and it cannot
  start a worker from a URL of the origin it came from.
- **M3**: `fetch::load` is for elements. Without `crossorigin` it uses the cached
  loads of the page: `ResourceLoader::fetch_if` follows a redirect only where the
  policy allows, and files where it went (`Resource::hops`), for the next one that
  asks. With `crossorigin` it is a CORS request, kept by the origin that asked.
  It tells whether the page may read the answer: `integrity` needs that, and
  `cssRules` throws without it. `Guarded` (paint) is a loader with these rules
  for code that knows no element (images, fonts, `@import`). The canvas and the text tracks
  of Epic 143 use the same function: what it says of an image decides whether a
  canvas is readable, and a track asks `media-src` on each hop.
- **M4** (`report.rs`): an external script is evaluated under its URL. An
  exception whose innermost script function is one of a script the page may not
  read is told as `Script error.`, without the value; a rejection is not told.
  Code that such a script makes with `eval` or `new Function` counts as its own.
  So is what its promises reject with, whatever that is.
  This holds for each load: a script the page loads with CORS as well is told in full there.
- **M5**: `pushState` and `replaceState` keep the user name and the password.
- **M6**: `import()` is refused in pages and workers; modules are not supported yet.

- **M7**: files are loaded only by what is a file itself or was made by one
  (`Client::is_file`; a `blob:` URL of a file page says so in the store).
  Only a page that is a file moves the window to one (`Shell::may_go`).
  `Client::secure` holds for all documents in a page that came over https.
  `fetch::prefetch` loads ahead, several at once, also what asks for CORS, by the
  same function as later. The key of an image in the renderer says how the element
  asks for it (`starfish_layout::image_key`), so one that the server refuses is not
  painted. `ResourceLoader::post_if` asks the policy about the redirects of a form.
  An error is of the script whose function threw it. Lines and events of an event
  stream are cut at 10 MiB.

- **Origins**: the origin of a message and that of the databases of a page come from
  the realm (`frames::origin_of_window`, `frames::client`), not from a script. `Storage`
  objects are shared through the top window, which only windows of its origin reach. The
  policy of a worker covers `eval` in it (`dom::csp::Hooks`).

- **M9**: a window knows its realm (`frames::Window`, the data of the global object),
  so `cross`, which says what a script gets of a window, compares the origins the two
  realms were made with and does not look for the window in the page.

- **M10**: what runs later runs as the window that made it. The hooks of the engine for
  jobs (`make_job_callback`, `call_job_callback`), the timers and the listeners keep that
  window; it is the one for messages, navigation and base URLs, and what a job throws is
  told to it. An entered window counts only for realms of its own origin
  (`frames::entered`). The microtasks run after each callback and before a window is
  left, also those that handlers of errors make. A frame that was removed is freed.

## Milestones

| # | What | Files | Check | Status |
|---|---|---|---|---|
| **E145-M1** | One function for the requests of scripts. | `net/src/{fetch,csp}.rs`, `js/src/dom/{fetch,csp}.rs`, `fetch.js` | `fetch/api/{cors,redirect,basic}`, `cors` | ✅ |
| **E145-M2** | Streams, sockets, workers and frames follow it. | `net/src/{sse,websocket}.rs`, `js/src/dom/{eventsource,websocket}.rs`, `js/src/worker/`, `frames.rs` | `content-security-policy/{connect,worker,frame,child}-src` | ✅ |
| **E145-M3** | Scripts, sheets, images: `crossorigin`, `integrity`, `nosniff`, redirects. | `net/src/{loader,cache,router,http}.rs`, `js/src/{collect,dom/{script,resource,sheets}}.rs`, `paint/src/lib.rs` | `fetch/nosniff`, `mixed-content` | ✅ |
| **E145-M4** | Errors of scripts of another origin. | `js/src/dom/{report,script}.rs` | `processing-model-2/*-cross-origin` | ✅ |
| **E145-M5** | The URL of `pushState`. | `js/src/dom/navigation.rs` | `e145_netsec` | ✅ |
| **E145-M6** | `import()` is refused. | `js/src/lib.rs`, `js/src/worker/scope.rs` | `import_is_refused` | ✅ |
| **E145-M7** | Files, secure pages, loads ahead with CORS, refused images, forms in frames. | `net/src/{fetch,loader,router,sse}.rs`, `layout/src/responsive.rs`, `paint/src/lib.rs`, `js/src/frames.rs`, `js/src/dom/report.rs` | `e145_netsec` | ✅ |
| **E145-M9** | Windows that left the page. | `js/src/frames.rs`, `js/src/dom/csp.rs` | `e145_netsec` | ✅ |
| **E145-M10** | Jobs, timers and listeners run as their window; removed frames are freed. | `js/src/{lib,frames}.rs`, `js/src/dom/{message,csp,report,view,timer,event}.rs`, `third_party/boa_engine` | `e145_netsec`, `e99_frames`, `boa_patches` | ✅ |
| **E145-M8** | Integration. | | | |

Tests: `crates/paint/tests/e145_netsec.rs` (pages that change the built-ins, over
two servers) and those of `net/src/fetch.rs`.

## Left

- `Range` is never safelisted, so it is asked for first.
- `xhr.open(…, user, password)` is ignored, so
  `send-authentication-competing-names-passwords` fails.
- `redirect-mode` needs the setters of `URL`; `beacon-cors` sends a `Blob` of
  another realm, which is not known as one.
