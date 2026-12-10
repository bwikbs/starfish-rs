# Roadmap — Epic 99: nested browsing contexts (`<iframe>`)

Tracking issue #2, epic issue #5. Runs after Epic 100 (order in
`docs/WPT.md`). Goal: an `<iframe>` — a placeholder box since E61-M2 —
loads and paints a real document, and the frames' scripts reach each other
(`contentWindow`, `parent`, `postMessage`).

Baseline (`tests/wpt/baseline/`, testharness from E102-M6):

| List | Tests | Subtests |
|------|-------|----------|
| th `html_postmessage` | 0 / 32 | 0 / 34 |
| th `frame-ancestors` | 0 / 11 | 0 / 12 |
| th `x-frame-options` | 0 / 5 | 0 / 147 |
| th `html_basic` | 179 / 568 | 1,805 / 3,108 |

New lists (pinned-WPT paths, first line `# source: E99-Mk`): E99-M4 adds
`tests/wpt/lists/testharness/webmessaging_channel.res` (the
`webmessaging/` `MessageChannel` / `MessageEvent` tests the C++ list
doesn't have); E99-M3 adds `tests/wpt/lists/testharness/html_iframe.res`
(`html/semantics/embedded-content/the-iframe-element/` and
`html/browsers/windows/` tests that need no navigation of the top window).

## C++ reference (bwikbs/starfish `bfb7295`, read only — no code is copied)

`src/core/dom/HTMLIFrameElement.cpp`, `src/core/layout/FrameReplacedIFrame.cpp`,
`docs/Spec.md` "Cross-origin script API access" and "X-Frame-Options". Read
with `git -C ~/workspace/work_lwe/work1/starfish show bfb7295:<path>`.

## Design

Two owners, one seam:

- **Scripts own the frames of a page that has a script context.** A frame's
  scripts must reach the parent's objects (`parent.document`,
  `iframe.contentWindow.foo`), so every frame of a page runs in the
  parent's Boa `Context`, each in its own realm with its own `DomState` /
  `Document` (E99-M3, `js/src/frames.rs`). The script side loads a frame
  when its element is inserted / its `src` changes, and reports the result
  through `ScriptSession::frames()` (live) or `ScriptOutcome::frames`
  (`run_scripts`): `FrameSnapshot { element, url, doc, frames }`.
- **The render owns one `Page` per frame.** `Page::children:
  HashMap<NodeId, ChildFrame>` (`paint/src/frames.rs`), `ChildFrame { page,
  viewport, origin }`. For an iframe element the script side reported, the
  child page is built from that snapshot's document without running
  scripts again; for any other iframe (a page without a script context, or
  before E99-M3 lands) the render loads the frame itself with
  `Page::load_with` — its scripts then run in a context of their own, with
  no access to the parent (`parent === window`).
- The child viewport is the iframe's content box: `frames::iframe_boxes`
  lists the `Embed` boxes of `<iframe>` elements after layout. (The script
  side, which loads before any layout, uses the `width` / `height`
  attributes or 300×150.)
- `Page::loader` is an `Rc` now, so child pages share it.

## Milestones

Each milestone owns its files; tests go in `#[cfg(test)] mod e99_tests` at
the end of a file you own (or a new `paint/tests/e99_*.rs` /
`js/tests/e99_*.rs`). Each writes `docs/design/E99-Mk.md` with a "C++
reference" section. WPT: run your lists before and after with `--jobs 3`
and your own `--port-offset` (M2 100, M3 200, M4 300, M5 400); `starfish
wpt report <results> --baseline tests/wpt/baseline` must show no regression
in them.

| Milestone | Scope | Files | Done-when | Status |
|-----------|-------|-------|-----------|--------|
| **E99-M1** | **Plan** + interfaces above. | `paint/src/{frames,lib}.rs`, `js/src/lib.rs`, docs | builds; render byte-identical | ✅ |
| **E99-M2** | **Load and paint**: `src`, `srcdoc`, `about:blank` (and no `src`); the child viewport is the content box; the child is painted clipped to the box (its own canvas background, scroll offset; scrollbars not needed); nested frames with a depth limit and a self-inclusion check; a child reported by `ScriptSession::frames()` / `ScriptOutcome::frames` is built from its snapshot instead of loaded; `X-Frame-Options` (`DENY`, `SAMEORIGIN`) and CSP `frame-ancestors` refuse the load (empty box); `loading="lazy"` may load eagerly. Frames re-sync when the parent syncs. `<embed>` / `<object>` keep the placeholder. | `paint/src/frames.rs`, `paint/src/lib.rs` (load / render / sync call sites), `paint/src/display.rs` (`emit_embed` only), `layout/src/boxtree.rs` (`Embed` arm only) | pixel tests: `src`, `srcdoc`, nested, refused; a page without iframes byte-identical and no slower | ✅ |
| **E99-M3** | **Script wiring**: a realm per frame in the parent's context (`js/src/frames.rs`): `contentWindow` / `contentDocument` (same origin; cross-origin `contentDocument` is null and `contentWindow` members throw `SecurityError` except the cross-origin-safe ones), `parent` / `top` / `frames` / `window.length` / `window[i]` / named access / `frameElement` / `self`, the iframe's `load` event (also for `about:blank`), reload on `src` / `srcdoc` change, `location` inside the frame, `document.referrer`, `name` / `window.name`; `ScriptSession::frames()` and `ScriptOutcome::frames` filled; timers, `fetch`, events work in every realm. | `js/src/frames.rs` (new), `js/src/lib.rs` (`frames` body, realm set-up), `js/src/globals.rs` (`parent` / `top`), `js/src/dom/navigation.rs` | a parent script changes the child's DOM and the snapshot shows it (test); cross-origin access throws `SecurityError` (test); `th:html_iframe` (new) recorded | ✅ |
| **E99-M4** | **Messaging**: `window.postMessage(message, targetOrigin \| options, transfer)` (target-origin check, structured clone, `SyntaxError` for a bad origin, async delivery as a task), `MessageEvent` (`data`, `origin`, `source`, `ports`, `lastEventId`, constructor / `initMessageEvent`), `MessageChannel` / `MessagePort` (`postMessage`, `start`, `close`, `onmessage` implicit start, port transfer through `postMessage`), `BroadcastChannel` if cheap. Written against "the target is a window object": it must work for the page's own window today and for another realm's window once E99-M3 lands. | `js/src/dom/message.rs` (new, + a `.js` shim), one registration line | same-window and channel round-trip tests; `th:html_postmessage`, `th:webmessaging_channel` (new) recorded | ✅ |
| **E99-M5** | **Input and sandbox** (after M2 + M3): in window mode, click / hover / focus / key / wheel go to the frame under the pointer or with focus; hit-testing, links and the caret cross frame boundaries; scrolling a frame; `sandbox` (no scripts without `allow-scripts`, opaque origin without `allow-same-origin`, no forms without `allow-forms`). | `cli/src/shell.rs`, `paint/src/lib.rs` (hit-test / event entry points), `paint/src/frames.rs` | a shell mock test clicks a button inside a frame and sees its handler run; smoke 124 | ✅ |
| **E99-M6** | **Integration**: `docs/examples/e99.html`, a saved real page with iframes compared by eye, BENCH (cost per frame), WPT table, `docs/PARITY.md`, `docs/HANDOFF.md`. | docs | no regression | ✅ |

Order: M2, M3 and M4 in parallel; M5 after M2 and M3 are on `main`.

Common done-when (every milestone): `cargo test --workspace` passes with no
warnings; `tests/golden/demo.png` byte-identical; window smoke test exits
124; no WPT regression in the lists you ran. (Release `bench` is measured
at integration.)

## Results (M6)

M2, M4, M3 and M5 integrated on `main` in that order (`b69eb03`,
`1604321`, `f087b3a`, `2f9b9a5`); 2,760 tests pass. Boa's realms carried
the design: every frame of a scripted page is a realm in the parent's
context, the render builds the child pages from `FrameSnapshot`s, and a
script-free page's frames are loaded by the render. At integration the
sender of a cross-frame `postMessage` was wired (`3325e23`:
`frames::enter` / `leave` name the running window; a cross-origin receiver
gets its own view of the sender).

WPT was not rerun at integration; the milestone runs are in `docs/WPT.md`
("Epic 99 — milestone runs only"): `html_postmessage` 0 → 27 / 32,
`webmessaging_channel` 83 / 95 (new), `html_iframe` 32 / 102 (new),
`html_basic` 196 → 216 / 568. Accepted regressions: six `body-margin-*`
reftests (missing `marginwidth` hints, visible now that frames render).

Known gaps: `otherWindow.eval` / `Function` can panic inside Boa; a
removed frame keeps `parent` / `top` and its timers; `window[i]` is
inherited, not own; the initial `about:blank` `load` is a task; a child is
laid out for its width only (`vh` sees the 4:3 viewport); every child
change re-renders the parent and copies the frame documents; no Tab into a
frame, horizontal frame scroll or `scroll` event; the framing check exists
twice (`net/src/framing.rs`, `paint/src/frames.rs`); no UA default border
for `<iframe>`. Not measured: release bench, cost per frame, a real site
with iframes.

Example: `docs/examples/e99.html` (+ `e99/child.html`, `e99.png`).

## Non-goals (deferred)

- Out-of-process frames, site isolation.
- `window.open`, auxiliary browsing contexts, `<frame>` / `<frameset>`.
- Navigating a frame by link click / form `target` beyond what M5 needs.
- `<object>` / `<embed>` documents; `allow` / permissions policy;
  `credentialless`; fenced frames.
