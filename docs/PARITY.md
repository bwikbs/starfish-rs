# Compatibility with C++ starfish — `docs/PARITY.md`

Reference: **`bwikbs/starfish bfb7295`** (2026-12-09), file `docs/Spec.md`
(4,071 lines; build-flag table at lines 33–72). Spec.md is not copied into this
repository; each row below cites its section (`§`) instead. WPT list names are
the C++ `tool/wpt/{testharness,reftest,crashtest}_lists/<name>.res` files at
the same commit, written `th:`, `ref:` and `crash:`.

rs state was decided on starfish-rs `bc76419` (Epic 96 done) and re-checked
after Epic 107 (E107-M7: the probe lines that changed were replaced, the rows
updated) and Epic 108 (E108-M6, the same) by code search and by the probe pages in `tools/parity/probes/`. `tools/parity/run.sh` renders each
page and prints its `PARITY …` lines; the **Reason** column quotes those lines
(`global CustomEvent undefined`) or a code-search fact (`file: fact`).

## How to update

- New reference commit: change the commit above, re-read the changed Spec.md
  sections (`git -C <cpp> diff <old> <new> -- docs/Spec.md tool/wpt`), add or
  edit rows.
- After an epic's integration milestone (plan rule): `cargo build &&
  tools/parity/run.sh`, update the rows the epic touched, and fill **Pass** from
  `docs/WPT.md` (E97-M7 fills the first baseline).
- New probe: add a line to the matching page in `tools/parity/probes/` (CSS: a
  `@supports` line with the next free `#cN` in `css.html`) and cite it here.

Legend:

- **C++**: what Spec.md claims — `yes`, `partial` (Spec.md lists gaps), `no`
  (Spec.md says unsupported), `flag` (behind a build flag that is off in the
  default Linux build).
- **rs**: `done` (the C++-claimed surface works in rs), `partial` (some of it),
  `none` (nothing of it). Where rs goes beyond C++ the note says so.
- **Epic**: the epic that owns the gap (E97-M7 placed the former `unassigned`
  rows: core DOM / CSS / parsing gaps → E107, which is done — its rows that
  are still partial moved to `later`; `later` = backlog with no epic yet); `—` when done or
  out of scope per the plan's non-goals (GPU/WebGL/WebGPU, WebRTC, WebAudio,
  real media playback and MSE, Shared/Service Workers, Tizen
  ports).
- **WPT lists**: a `crash:` list belongs to the row that cites the `th:` or
  `ref:` list of the same name; rows name `crash:` only when there is none.
- **Pass**: tests passing / run per cited list, from the E98-M6 baseline (testharness lists: the E102-M6 baseline; rows E100 touched: the milestone runs in `docs/ROADMAP-epic100.md`)
  (`docs/WPT.md`); `—` when the row cites no list.

Probe caveats: `css.html` asks "does the declaration parse *and* change the
computed style" (`style/src/supports.rs`), so a value equal to the initial one,
or a layer longhand without a layer (`background-position` alone), reads `no`;
those rows use code search. `getComputedStyle` runs before layout, so container
queries cannot be seen by the probe. Interface objects (`typeof Comment`) are
reported separately from instance members (`d.createComment`): most rs DOM
objects are plain objects with no global constructor.

## Build-Conditional Surface (§Build-Conditional Surface, lines 33–72)

| # | Area | C++ | rs | Epic | WPT lists | Pass | Reason / notes |
|---|------|-----|----|------|-----------|------|----------------|
| B1 | Compile-time feature gates (canvas, multimedia, workers, IDB, WebSocket, TTS, animation, `-webkit-` aliases, obsolete spec …) | yes | partial | — | — | — | Cargo features `js`, `canvas`, `svg-filters`, `workers`, `websocket`, `web-fonts`, all in `default` (E104-M5, `docs/design/E104-M5.md`; rows B2, B5 and B8). `js`, `svg-filters`, `web-fonts` have no C++ switch; animations and aliases are always built |
| B2 | Canvas (`STARFISH_ENABLE_CANVAS`) | yes | done | — | th:2dcontext | th 589/634 | feature `canvas` (off: `getContext()` is null, as in C++); see D8 |
| B3 | Multimedia `<video>`/`<audio>`/`<track>` (`MULTIMEDIA`, ffmpeg, ESPP, tcore) | yes | partial | — | th:html_media_muted | th 0/1 | non-goal (real playback/MSE); rs draws poster/placeholder only (`layout/src/boxtree.rs` Media box) |
| B4 | WebGL (`WEBGL=1`) | flag | none | — | crash:webgl | crash 1/1 | non-goal; `member d.createElement('canvas').getContext('webgl') null` |
| B5 | Workers (`WORKER`, `SHARED_WORKER`, `SERVICE_WORKER`) | flag | partial | — (shared/service) | th:worker, th:serviceworker | th 83/128, th 0/0 | feature `workers` (off: `Worker` undefined); `global Worker function` (dedicated, `js/src/worker/`, E102-M4); `global SharedWorker undefined` |
| B6 | IndexedDB (`IDB=1`) | flag | partial | — (workers, cross-realm) | th:indexeddb | th 0/3 | feature `idb`, off by default like C++ (E106-M2, `docs/design/E106-M2.md`): with it, `tests/wpt/features/indexeddb.res` 189/223 tests, 1,511/1,563 subtests; databases kept in files. Default build: `global indexedDB undefined` |
| B7 | WebRTC / WebAudio / AudioWorklet | flag / yes / flag | none | — | th:webrtc, th:webaudio_* | th 1/1 | non-goal; `global RTCPeerConnection undefined`, `global AudioContext undefined` |
| B8 | WebSocket (`STARFISH_ENABLE_WEBSOCKET`) | yes | done | — | th:websocket | th 197/261 | feature `websocket` (off: `WebSocket` undefined, as in C++); `global WebSocket function` (WS1) |
| B9 | Web Speech TTS (`STARFISH_ENABLE_TTS`) | yes | none | later | — | — | `global speechSynthesis undefined` (T1) |
| B10 | A11y touch exploration, legacy touch APIs | yes / flag | partial | later | th:touch_events | th 1/1 | Touch Events since Epic 177; no touch exploration, and `cli/src/window.rs` has no touch screen (`minifb`) |
| B11 | CSS transitions & animations (`STARFISH_ENABLE_ANIMATION`) | yes | partial | later | th:css_css-animations, th:css_css-transitions | th 8/19, th 4/21 | see C36–C37; Web Animations entry points none (D20) |
| B12 | CSS `-webkit-` aliases | yes | partial | later | — | — | see C50 |
| B13 | Obsolete spec (`STARFISH_ENABLE_OBSOLETE_SPEC`) | yes | none | later | — | — | `member window.event undefined` (O1) |
| B14 | WebAssembly (`ENABLE_WASM`) | flag | partial | — (exceptions, GC, threads) | th:wasm_* | th 58/164, th 9/26, th 27/56 | feature `wasm`, on by default (E165, `docs/ROADMAP-epic165.md`); `global WebAssembly object` |
| B15 | WebCrypto (`WEBCRYPTO=1`) | flag | partial | later (RSA, ECDH, AES-CBC/CTR/KW, P-521: no crate) | th:webcrypto | th 2/93 | feature `webcrypto`, off by default like C++ (E106-M3, `docs/design/E106-M3.md`): with it, `tests/wpt/features/webcrypto.res` 41/93 tests, 24,247/27,359 subtests, over `ring`. Default build: `global crypto.subtle undefined` |
| B16 | `Intl` (`RUNTIME_ICU`) | yes | partial | later (default build, gaps) | — | — | feature `intl` (E106-M4, `docs/design/E106-M4.md`): Boa's ICU4X `Intl` and `Temporal`, +17.9 MB; off by default (C++ has it on). Default build: `global Intl undefined`; `member newDate(0).toLocaleDateString('ko-KR') throws` |
| B17 | Web Device API `window.tizen` | flag | none | — | — | — | non-goal (Tizen port); `global tizen undefined` |
| B18 | Headless paint / accurate headless layout | yes | done | — | — | — | `starfish render` is headless and lays out with real fonts (`cli/src/main.rs`) |
| B19 | CDP server (`STARFISH_ENABLE_CDP`) | flag | done | — | — | — | `starfish serve --cdp PORT` (`crates/cdp`): Target, Page, Runtime, DOM, Input, Emulation, Network (events, bodies, cookies, headers), Fetch (requests, not responses), Accessibility; Puppeteer and Playwright connect |

## Encoding Scheme (§Encoding Scheme)

| # | Area | C++ | rs | Epic | WPT lists | Pass | Reason / notes |
|---|------|-----|----|------|-----------|------|----------------|
| E1 | Document/CSS/JS encoding | UTF-8 only | done | — | ref:encoding, crash:encoding | ref 1/1, crash 0/0 | rs goes beyond C++: BOM → Content-Type `charset` → `<meta charset>` prescan → windows-1252 (`net/src/encoding.rs`, E98-M2); `encoding euc-kr decoded` |

## HTML (§HTML, §Additional supported tags)

Rendering of most tags is solid in rs; the per-element IDL members are thin
because elements are generic objects (`global HTMLDivElement undefined`).

| # | Area | C++ | rs | Epic | WPT lists | Pass | Reason / notes |
|---|------|-----|----|------|-----------|------|----------------|
| H1 | Global attributes (`class`, `id`, `style`, `dir`, `lang`) | yes | partial | later | th:html_basic, ref:html | th 179/568, ref 355/471 | attributes work (`selector match [lang=it]`); `member p.dir string`, `member p.lang string` |
| H2 | Document metadata: `html`, `head`, `body`, `base`, `title`, `meta` | yes | partial | later | th:html_basic | th 179/568 | `<base href>` works (E90/E93, `tag base.href string`); `tag title.text undefined`, `tag meta.content string` (should be `"b"`) |
| H3 | `link rel=stylesheet`, `style` (with `media`) | yes | partial | later | th:html_basic | th 179/568 | sheets load and apply; `tag link.sheet null`, `tag style.sheet null` |
| H4 | `script` (`src`, inline, script-inserted) | yes | done | — | th:html_basic | th 179/568 | `tag script.src string`; E95-M6 runs script-inserted scripts; `charset` attr ignored like C++ |
| H5 | Sections, grouping, text-level (`h1–h6`, `p`, `div`, `span`, `br`, `pre`, `hr`, `strong`, `b`, `i`, `u`, `s`, `mark`, `dfn`, `q`, `blockquote`, `ins`, `del`, `data`, `font`) | yes | partial | later | ref:html, ref:css_CSS2 | ref 355/471, ref 1349/2936 | all render (UA sheet `style/src/ua.rs`, `font` hints `style/src/hints.rs`); `tag h1.align string`, `tag font.color string`, `tag q.cite string`, `tag data.value string` |
| H6 | Lists `ul`, `ol`, `li`, `dl`, `dt`, `dd` | yes | partial | later | th:css_css-lists, ref:css_css-lists | th 4/12, ref 26/43 | markers render (E91/E93); `tag ol.start number`, `tag li.value number` |
| H7 | `img` (`src`, `width`, `height`, `alt`; png/jpg/bmp), `map`/`area` | yes | partial | later | th:html_basic, ref:html | th 179/568, ref 355/471 | images, `srcset`/`<picture>` (`layout/src/responsive.rs`) render; `tag img.naturalWidth number`, `tag img.complete boolean`, `tag map.areas object` |
| H8 | Tables `table`…`td`/`th`, `caption`, `col`, `colgroup` | yes | partial | later | th:css_css-tables, ref:css_css-tables | th 113/115, ref 153/154 | layout in `layout/src/table.rs`; `tag table.rows object`, `tag table.insertRow function`, `tag tr.cells object`, `tag td.colSpan number` |
| H9 | Forms `form`, `input` (text…time, range), `button`, `select`, `option`, `optgroup`, `textarea`, `label`, `output`, `fieldset`, `legend` | yes | partial | later | th:html_textfieldselection, ref:html_semantics_forms_the-input-element, ref:css_css-forms | th 9/11, ref 15/16, ref 1/2 | E101: the `<select>` drop-down popup in the window (`cli/src/popup.rs`), `select.value` / `selectedIndex` / `options`, `option.selected`, text-control selection (`selectionStart`, `setSelectionRange`, `setRangeText`, `select()`); left: `form.submit`, `defaultValue` / dirty-value flag, `selectedness` apart from the `selected` attribute; before E101: controls render and edit (E83–E84), `tag input.value string`, `tag form.elements object`, `tag input.checkValidity function`; `tag select.options undefined`, `tag form.submit function`, `tag input.setSelectionRange undefined`, `tag label.control null`, `tag output.value string` |
| H10 | `canvas` | yes | done | — | th:2dcontext | th 589/634 | `tag canvas.getContext function`, `toDataURL` / `toBlob` (E100-M5); see D8 |
| H11 | `video`, `audio`, `source`, `track` | yes | partial | — | th:html_media_muted, ref:webvtt | th 0/1, ref 0/2 | non-goal (playback); poster/placeholder box only; `tag video.play undefined`, `tag audio.paused undefined`, `tag track.track undefined` |
| H12 | `object`, `param`, `embed` | yes | partial | later | ref:html | ref 355/471 | bordered placeholder box (`layout/src/boxtree.rs` Embed); `tag object.data string`, `tag param.value string` |
| H13 | `iframe` (`src`, `allowfullscreen`, `allow`) | yes | done | — | th:html_basic, th:html_iframe, th:html_postmessage | th 216/568, th 32/102, th 27/32 | `paint/src/frames.rs` + `js/src/frames.rs` (E99): `src` / `srcdoc` / `about:blank`, nested, clipped paint, input, `sandbox`; `tag iframe.contentWindow` / `contentDocument`; no `allow` / `loading=lazy` / `<iframe>` default border in the UA sheet |
| H14 | `dialog` | partial | partial | later | ref:html | ref 355/471 | UA style for `dialog[open]`; `tag dialog.showModal function` |
| H15 | `details` / `summary` | yes | partial | later | th:html_details | th 0/8 | disclosure rendering (`layout/src/boxtree.rs`); `tag details.open boolean` |
| H16 | `template`, `slot` (declarative shadow DOM) | yes | partial | later | th:shadow_dom_basic, ref:shadow-dom | th 8/32, ref 15/20 | `tag template.content object`, `tag slot.assignedNodes function`; `shadowRootMode` not checked by probe |
| H17 | DOCTYPE / document modes | HTML5 only | done | — | ref:html | ref 355/471 | rs also has quirks mode and `compatMode` (E90/E91; `member d.compatMode string`) — beyond C++ |
| H18 | XML MIME types parsed as HTML, CDATA | yes | partial | later | ref:xml, crash:xml | ref 0/0, crash 7/7 | `member d.createCDATASection undefined`; E107-M3: `.xht` / `.xhtml` / `.xml` URLs use the XML parser (`html/src/xml.rs`), chosen by extension, not Content-Type |

## DOM (§DOM)

| # | Area | C++ | rs | Epic | WPT lists | Pass | Reason / notes |
|---|------|-----|----|------|-----------|------|----------------|
| D1 | Interface objects on the global (`Comment`, `Attr`, `HTMLDivElement`, `DOMException`, `EventTarget` …) | yes | done | — | th:dom_basic, ref:dom | th 80/179, ref 1/2 | Epic 107 closed it; the reason before, with the probe lines updated: only `Node`, `Element`, `Document`, `Text`, `HTMLElement` are functions; `global Comment function`, `global DOMException function`, `global EventTarget function`, `global HTMLDivElement function` |
| D2 | Node / Element / ParentNode / ChildNode core | yes | done | — | th:dom_basic, crash:dom | th 80/179, crash 20/21 | Epic 107 closed it; the reason before, with the probe lines updated: tree, `closest`, `matches`, `before/after/append`, `insertAdjacentHTML`, `toggleAttribute`, `attachShadow` are functions; `member p.getRootNode function`, `member p.isEqualNode function`, `member p.normalize function`, `member p.replaceChildren function`, `member p.getAttributeNS function`, `member p.click function`, `member p.tabIndex number`, `member p.hidden boolean`, `member p.innerText string` |
| D3 | Document (create*, collections, state) | yes | partial | later | th:dom_basic, th:html_allcollection | th 80/179, th 0/2 | `createElement`, `createRange`, `createTreeWalker`, `implementation.createHTMLDocument`, `cookie`, `styleSheets` present; `member d.createElementNS function`, `member d.createComment function`, `member d.createEvent function`, `member d.importNode function`, `member d.forms object`, `member d.all undefined`, `member d.readyState undefined`, `member d.write undefined`; `member d.characterSet string` (E98), `member d.elementFromPoint undefined` |
| D4 | DOMTokenList, DOMStringMap, NamedNodeMap, HTMLCollection, NodeList | yes | partial | later | th:dom_basic | th 80/179 | `member p.classList object`, `member p.dataset object`, `member p.attributes object`; `member p.getAttributeNode function`, constructors undefined |
| D5 | Traversal: NodeIterator, TreeWalker, NodeFilter | yes | done | — | th:dom_basic | th 80/179 | `global NodeIterator function`, `global TreeWalker function`, `global NodeFilter object` (E52-M2) |
| D6 | Range | yes | partial | later | th:dom_basic, th:selection | th 85/179, th 11/51 | E101-M2: real boundary points and mid-text offsets (`toString`, `deleteContents`, `cloneRange`, `new Range()`); not live (boundary points are not adjusted on DOM changes); `surroundContents`, `getBoundingClientRect`, `StaticRange` missing |
| D7 | Selection | yes | partial | later | th:selection, th:selection_api, ref:selection, crash:selection | th 11/51, th 2/22, ref 2/2, crash 22/22 | E101-M2: `getSelection()` and the `Selection` interface on `Document::selection`, `selectionchange` / `selectstart`, highlight with `::selection` colours, drag / double / triple click in the window (`js/src/dom/selection.rs`, `paint/src/selection.rs`, `cli/src/select.rs`); no `modify`, no live ranges, no selection inside frames; 28 `selection` tests need `createProcessingInstruction` |
| D8 | Canvas 2D (`CanvasRenderingContext2D` mixins, `ImageData`, `TextMetrics`, `Path2D`, `ImageBitmap`) | yes | partial | later | th:2dcontext | th 36/634 | `global Path2D function`, `ImageData`, `CanvasPattern`, `DOMMatrix` (2D), `getImageData` / `putImageData`, `createPattern`, `roundRect`, `filter`, all composite modes (E100-M5); no `ImageBitmap` / `OffscreenCanvas` / `Image()`, text metrics without fonts |
| D9 | CSSOM: `StyleSheet(List)`, `CSSStyleSheet`, `CSSRule` family, `CSSStyleDeclaration`, `MediaList` | yes | partial | later | th:css_cssom, th:css_cssom_basic, ref:css_cssom | th 17/54, th 0/3, ref 3/8 | read-only `document.styleSheets`/`cssRules` (E52-M1, `cssom.rs`: no `insertRule`, no at-rule objects); `member p.style.setProperty function`; `global CSSStyleSheet function`, `global CSS object`, `at-rule cssRules.length 1` (sheet with 16 rules) |
| D10 | `MediaQueryList` / `matchMedia` | yes | partial | later | th:css_mediaqueries | th 0/0 | `global matchMedia function`; listeners are no-ops (`js/src/dom/media.rs`); since then they are told, in frames as well (E105, E207) |
| D11 | Geometry: `DOMMatrix`, `DOMPoint`, `DOMRect(List)`, `DOMQuad` | yes | partial | later | th:css_cssom-view, th:css_cssom_view, ref:css_cssom-view | th 11/41, th 1/2, ref 2/9 | `member p.getBoundingClientRect function`, `member p.getClientRects function`; `global DOMMatrix undefined`, `global DOMRect undefined`, `global DOMPoint undefined` |
| D12 | Element/Window scrolling & view (`scrollTop`, `scrollTo`, `scrollIntoView`, `offset*`, `client*`) | yes | partial | later | th:css_cssom-view, th:css_cssom-view-1_dev_basic | th 11/41, th 7/16 | `member p.scrollTop number`, `member p.offsetWidth number`, `member window.scrollX number`; `member p.scrollIntoView undefined`, `member p.scrollTo undefined`, `member window.scrollTo undefined`, `member window.innerWidth undefined`; since then all of them, with smooth scrolling, negative offsets and promises (E105, E207); no `getBoxQuads` |
| D13 | Shadow DOM: `ShadowRoot`, slots, `Slottable`, retargeting | yes | partial | later | th:shadow_dom_basic, ref:shadow-dom, crash:shadow-dom | th 8/32, ref 15/20, crash 21/21 | `member p.attachShadow function`, `member p.assignedSlot null` (present; not slotted); `global ShadowRoot function`, `member d.adoptedStyleSheets object` |
| D14 | Custom elements (`CustomElementRegistry`) | yes | partial | later | th:custom-elements | th 5/24 | `member customElements.define function`, `member customElements.whenDefined function`; `member customElements.upgrade function`, `member p.attachInternals undefined` |
| D15 | Observers: Mutation / Intersection / Resize | yes | done | — | th:intersection-observer, ref:intersection-observer, ref:resize-observer, crash:resize-observer | th 0/8, ref 0/0, ref 1/1, crash 0/0 | all three constructors are functions and deliver callbacks (E19-M3, E43-M1/M2); MutationObserver records are coarse (no `oldValue`, `observer.rs`) |
| D16 | `DOMParser`, `XMLSerializer`, `XMLDocument` | yes | partial | later | th:dom_parsing_basic, crash:domparsing | th 3/9, crash 3/3 | `global DOMParser function`, `global XMLSerializer function`; `global XMLDocument function` |
| D17 | Window, Location, History, Screen, timers | yes | partial | later | th:html_basic, th:page_visibility_basic | th 216/568, th 0/3 | `location.*`, `history.pushState`, timers, `requestAnimationFrame`, `queueMicrotask`, `structuredClone` present; `global self undefined`, `global screen undefined`, `global devicePixelRatio undefined`, `global open function`, `global alert function`, `member window.dispatchEvent function`, `member d.visibilityState undefined` |
| D18 | `FontFace` / `FontFaceSet` (`document.fonts`) | yes | partial | later | th:css_css-font-loading, ref:css_css-font-loading | th 0/2, ref 2/2 | `global FontFace function`, `global document.fonts object` (`@font-face` itself works, A3) |
| D19 | Media DOM: `HTMLMediaElement`, `TextTrack*`, `VTTCue`, `TimeRanges`, `MediaSource`, `SourceBuffer` | yes | partial | — | th:media_source, th:html_media_muted, ref:webvtt | th 1/7, th 0/1, ref 0/2 | non-goal (playback/MSE); `global HTMLMediaElement function`, `global MediaSource undefined`, `global VTTCue undefined` |
| D20 | Web Animations (`Animation`, `Element.animate`, `getAnimations`) | yes | done | — | th:web-animations, th:web-animations_api | th 1/1, th 36/64 | `global Animation function`, `KeyframeEffect`, `DocumentTimeline`, `member p.animate function`, `document.getAnimations` (E100-M4); shortcut: `composite` replace only, `getComputedStyle` doesn't see animated values |
| D21 | `MessageChannel` / `MessagePort` | yes | done | — | th:html_postmessage, th:webmessaging_channel | th 27/32, th 83/95 | `global MessageChannel function`, `MessagePort`, `BroadcastChannel` (same realm only) (E99-M4) |
| D22 | `Touch`, `TouchList` | yes | done | — | th:touch_events | th 1/1 | Epic 177 |
| D23 | `contentEditable`, `designMode`, `execCommand` | partial | partial | later | th:editing_basic, crash:editing | th 5/22, crash 119/119 | E101-M4: `contentEditable`, `isContentEditable`, `designMode`, typing / delete / Enter / arrows in an editing host with `beforeinput` / `input`, `execCommand` (9 commands) (`dom/src/editing.rs`), `insertHTML` and a paste with its formats (E192); no undo, lists; blocks are told by tag name — beyond C++ (`execCommand` is unimplemented there) |
| D24 | Storage (`localStorage`, `sessionStorage`) | yes | partial | E106 | th:webstorage | th 4/34 | `global localStorage object`; in-memory per render, `global Storage undefined` (`js/src/dom/storage.rs`) |
| D25 | Fullscreen API | yes | partial | later | th:fullscreen, ref:fullscreen, crash:fullscreen | th 0/5, ref 0/0, crash 1/1 | `member p.requestFullscreen function`, `member d.fullscreenElement null` |
| D26 | Performance (`performance`, `PerformanceEntry`) | yes | partial | later | — | — | `global performance.now function`; `global performance.getEntries function`, `member performance.mark function` |
| D27 | Crypto (`getRandomValues`, `randomUUID`) | yes | done | — | — | — | `global crypto.getRandomValues function`, `global crypto.randomUUID function` (subtle: B15) |

## Events (§Events)

| # | Area | C++ | rs | Epic | WPT lists | Pass | Reason / notes |
|---|------|-----|----|------|-----------|------|----------------|
| V1 | `Event`, `EventTarget`, listeners, `on*` handlers | yes | partial | later | th:dom_basic, crash:dom_events | th 80/179, crash 2/2 | `global Event function`, `window.addEventListener function`; `member newEvent('x').composedPath function`, `…stopImmediatePropagation undefined`, `…timeStamp undefined`, `member d.createEvent function`; bubbling is "optional cheap bubble" (`js/src/dom/event.rs`) |
| V2 | `CustomEvent` | yes | done | — | th:dom_basic | th 80/179 | Epic 107 closed it; the reason before, with the probe lines updated: `global CustomEvent function` |
| V3 | UI events: `UIEvent`, `MouseEvent`, `KeyboardEvent`, `FocusEvent`, `InputEvent`, `WheelEvent` | yes | done | — | th:uievents_wheel, crash:uievents | th 1/1, crash 0/0 | Epic 107 closed it; the reason before, with the probe lines updated: the window shell fires click/dblclick/mouse*/key*/focus*/input/change/submit/scroll; constructors `global MouseEvent function`, `global KeyboardEvent function`; no `wheel` dispatch (no `"wheel"` in `js/src`, `cli/src`) |
| V4 | `PointerEvent`, `TouchEvent` | yes | done | — | th:touch_events, crash:pointerevents | th 1/1, crash 0/0 | Epics 177, 190; one coalesced event, none predicted |
| V5 | `CompositionEvent` | yes | partial | later | — | — | E101-M5: the shell fires `compositionstart` / `update` / `end` from `Input::composition`; the minifb window reports committed text only, so no real IME drives it |
| V6 | `ErrorEvent`, `PromiseRejectionEvent`, `ProgressEvent` | yes | partial | later | th:html_unhandled_promise_rejections, th:xhr_basic | th 0/2, th 106/141 | `global ErrorEvent function`, `global PromiseRejectionEvent function`, `global ProgressEvent function`, `member window.onerror null` |
| V7 | `MessageEvent`, `StorageEvent`, `HashChangeEvent`, `PopStateEvent` | yes | partial | later | th:html_postmessage, th:webstorage | th 27/32, th 4/34 | `hashchange`/`popstate` fire (`js/src/dom/navigation.rs`); all four constructors undefined |
| V8 | `AnimationEvent`, `TransitionEvent` | yes | partial | later | th:css_css-animations, th:css_css-transitions | th 8/19, th 4/21 | `global AnimationEvent function`; no `animation*`/`transition*` dispatch in `js/src`, `cli/src` |
| V9 | `ToggleEvent`, `CloseEvent`, `MediaQueryListEvent`, `SecurityPolicyViolationEvent` | yes | partial | later | th:html_details, th:csp | th 0/8, th 44/76 | `toggle` fires on `details`; `global CloseEvent function`, `global SecurityPolicyViolationEvent function` (E102); `ToggleEvent`, `MediaQueryListEvent` undefined |

## Obsolete (§Obsolete)

| # | Area | C++ | rs | Epic | WPT lists | Pass | Reason / notes |
|---|------|-----|----|------|-----------|------|----------------|
| O1 | `Document.width`/`height`, `Window.event` | yes | none | later | — | — | `member d.width undefined`, `member window.event undefined` |

## CSS (§CSS, CSS runtime-caveat subsections of §Additional Supported APIs)

Row values come from `css.html` (`css <group> yes|no <decl>`); "no" lists the
probed declarations that failed.

| # | Area | C++ | rs | Epic | WPT lists | Pass | Reason / notes |
|---|------|-----|----|------|-----------|------|----------------|
| C1 | Margin, padding | yes | done | — | th:css_css-box, ref:css_css-box | th 16/29, ref 0/2 | `css box yes` for all |
| C2 | Border (+ `border-image`, `border-radius`) | yes | done | — | th:css_css-borders, ref:css_css-borders, crash:css_css-borders | th 0/0, ref 14/23, crash 2/2 | Epic 107 closed it; the reason before, with the probe lines updated: per-corner longhands missing: `css border yes border-top-left-radius: 4px` |
| C3 | Logical properties (`border-block-*`, `margin-inline-*`, `inset-*`, `inline-size` …) | yes | done | — | th:css_css-logical, ref:css_css-logical | th 14/51, ref 0/5 | Epic 107 closed it; the reason before, with the probe lines updated: `css logical yes inset: 1px` (shorthand); rest yes |
| C4 | Outline | yes | done | — | th:css_css-ui | th 18/32 | `css outline yes` for all |
| C5 | `display` values | yes | partial | later | th:css_css-display, ref:css_css-display, crash:css_css-display | th 8/13, ref 69/93, crash 2/2 | `css display yes display: list-item`, `…ruby`, `…-webkit-box`, `…math`; `contents`, `flow-root`, two-value forms yes |
| C6 | Position, `top/right/bottom/left`, `z-index` | yes | done | — | th:css_css-position, ref:css_css-position, crash:css_css-position | th 84/85, ref 185/191, crash 14/14 | `css position yes` incl. `sticky` |
| C7 | Floats | yes | done | — | ref:css_CSS2 | ref 1349/2936 | `css float yes` |
| C8 | Flexbox | yes | done | — | th:css_css-flexbox, ref:css_css-flexbox, crash:css_css-flexbox | th 35/88, ref 276/517, crash 25/25 | Epic 107 closed it; the reason before, with the probe lines updated: `css flex yes order: 2`, `css flex yes flex-flow: row wrap` (no `"order"`/`"flex-flow"` in `style/src`); named sides, baselines on both axes, `visibility: collapse` (E206) |
| C9 | Box alignment, `gap` | yes | done | — | th:css_css-align, ref:css_css-align, ref:css_css-gaps | th 6/21, ref 4/14, ref 9/16 | `css align yes` for all |
| C10 | Grid | yes | partial | later | th:css_css-grid, ref:css_css-grid, crash:css_css-grid | th 5/53, ref 123/222, crash 27/28 | `css grid no grid-template: …`, `grid-auto-rows`, `grid-auto-columns`, `grid-auto-flow: column` (only `dense` read), `grid-gap`, `grid: auto / 1fr`, `repeat(auto-fill, …)`; rs also parses `subgrid`/`masonry` |
| C11 | `direction`, `unicode-bidi`, writing modes | partial (no `writing-mode`) | done | — | th:css_css-writing-modes, ref:css_css-writing-modes | th 2/6, ref 39/67 | `css writing yes writing-mode: vertical-rl`, `sideways-*`, laid out in turned frames (`layout/src/turn.rs`, Epic 208) — beyond C++ |
| C12 | Sizing: `width`/`height`/min/max, `box-sizing` | yes | partial | later | th:css_css-sizing, ref:css_css-sizing, crash:css_css-sizing | th 11/30, ref 86/288, crash 7/7 | `css sizing yes width: fit-content`, `min-content`, `max-content`, `stretch` |
| C13 | `aspect-ratio` | yes | done | — | ref:css_css-sizing | ref 86/288 | `css sizing yes aspect-ratio: 16 / 9` |
| C14 | `line-height`, `vertical-align` | yes | done | — | th:css_css-inline, ref:css_css-inline | th 2/3, ref 35/51 | `css inline yes` (`text-box-trim` no, not in C++ either) |
| C15 | Overflow, `text-overflow`, line clamp | partial | done | — | th:css_css-overflow, ref:css_css-overflow | th 8/24, ref 79/137 | `css overflow yes overflow: clip`, `… line-clamp: 2`; `overflow-clip-margin` no (C++ no too) |
| C16 | Scroll module (`scroll-behavior`, snap, `scrollbar-*`, `overscroll-behavior`) | no | partial | later | ref:css_css-scroll-snap, ref:css_css-scrollbars, ref:css_css-scroll-anchoring | ref 1/1, ref 9/12, ref 0/0 | beyond C++: `css scroll yes scroll-snap-type: x mandatory`, `scrollbar-width`; no `overscroll-behavior`, `overflow-anchor`; `scroll-behavior`, `scroll-margin` and `scroll-padding` for `scrollIntoView` (E207) |
| C17 | `visibility`, `content-visibility`, `opacity` | yes | done | — | th:css_css-display | th 8/13 | `css visibility yes` for all |
| C18 | Generated content, counters, quotes | yes | partial | later | th:css_css-content, ref:css_css-content, ref:css_css-counter-styles | th 0/0, ref 5/23, ref 10/34 | `::before`/`::after` content works (`style/src/cascade.rs`; the probe's `content` lines are false negatives); `css content no counter-set: c 2` |
| C19 | Color values & functions | yes | done | — | th:css_css-color-3_dev_basic, th:css_css-color-4_dev_basic, ref:css_css-color | th 0/1, th 19/24, ref 78/139 | Epic 107 closed it; the reason before, with the probe lines updated: modern space syntax missing: `css color yes color: rgb(1 2 3)`, `no color: rgb(1 2 3 / 50%)`, `no color: hsl(10 20% 30%)` (`css/src/color.rs` `parse_rgb` splits on commas); `lab`/`oklch`/`color-mix`/relative colors yes |
| C20 | `color-scheme`, forced colors | no | none | later | th:css_css-color-adjust, ref:css_css-color-adjust | th 0/0, ref 1/13 | `css color no color-scheme: dark`, `no forced-color-adjust: none` |
| C21 | Background (+ `background-blend-mode`) | yes | partial | later | th:css_css-backgrounds, th:css_css-backgrounds-3_dev_basic, ref:css_css-backgrounds | th 9/36, th 0/3, ref 123/321 | shorthand with position/size/repeat/attachment/origin yes; `css background yes background-position-x: 1px` |
| C22 | Images: gradients, `image-set`, `object-fit`, `image-rendering` | yes | partial | later | th:css_css-images, ref:css_css-images, crash:css_css-images | th 0/3, ref 69/99, crash 6/6 | `css images no … cross-fade(…)`, `no image-orientation: none`; gradients incl. conic yes |
| C23 | Font properties | partial | partial | later | th:css_css-fonts, ref:css_css-fonts, crash:css_css-fonts | th 4/10, ref 79/107, crash 9/9 | `css font yes font-size: 12pt` (absolute units, C44), `no font-stretch`, `font-synthesis`, `font-size-adjust`, `font-optical-sizing`; `font-feature-settings`/`font-variation-settings` yes — beyond C++ |
| C24 | Text (`text-align`, `white-space`, wrapping, breaking, spacing) | partial | partial | later | th:css_css-text, ref:css_css-text, crash:css_css-text | th 44/122, ref 247/607, crash 30/30 | `css text no text-align-last`, `white-space-collapse: preserve`, `line-break: strict`, `-webkit-text-fill-color`, `-webkit-text-stroke`; `text-wrap: balance`, `hyphens`, `text-emphasis` yes |
| C25 | Text decoration, `text-shadow` | yes | partial | later | th:css_css-text-decor, ref:css_css-text-decor | th 2/6, ref 57/78 | `css decor yes text-underline-position: under`, `yes text-decoration-skip-ink: none` |
| C26 | Table properties | yes | partial | later | th:css_css-tables | th 113/115 | `css table yes empty-cells: hide` |
| C27 | Transforms (2D/3D) | yes | partial | later | th:css_css-transforms, th:css_css-transforms-1_dev_basic, ref:css_css-transforms | th 1/15, th 0/3, ref 189/362 | `css transform no perspective: 100px`, `perspective-origin` (accepted, ignored: `style/src/properties.rs` "true 3D is a non-goal"), `transform-box` |
| C28 | UI: `cursor`, `user-select`, `caret-color`, `pointer-events`, `appearance`, `resize` | partial | done | — | th:css_css-ui, ref:css_css-ui | th 18/32, ref 347/500 | Epic 107 closed it; the reason before, with the probe lines updated: `css ui yes cursor: pointer`, `no user-select: none`, `no resize: both`, `no touch-action: none` |
| C29 | Lists (`list-style*`) | yes | partial | later | th:css_css-lists, ref:css_css-lists | th 4/12, ref 26/43 | `css list yes list-style-type: lower-roman`, `yes list-style-type: "-"`, `yes list-style-position: inside` (shorthand form yes) |
| C30 | `box-shadow` | yes | done | — | th:css_css-backgrounds | th 9/36 | `css effects yes` incl. inset lists (E95) |
| C31 | Filters, blend modes, `isolation`, `backdrop-filter` | partial | partial | later | th:css_filter-effects, th:css_compositing, ref:css_filter-effects, ref:css_compositing | th 0/1, th 1/3, ref 81/131, ref 10/21 | `css effects no filter: url(#f)`; `filter: blur()/drop-shadow()`, `backdrop-filter`, `isolation` yes |
| C32 | Masking: `clip`, `clip-path`, `mask-*` | partial | partial | later | th:css_css-masking, ref:css_css-masking, crash:css_css-masking | th 5/11, ref 62/174, crash 2/2 | `css effects no clip: rect(…)`, `no clip-path: url(#c)`, `no mask-composite: intersect`; basic shapes and `mask` shorthand yes |
| C33 | `box-decoration-break` | yes | none | later | ref:css_css-break | ref 12/34 | `css effects no box-decoration-break: clone` |
| C34 | `will-change`, `contain`, `@container` units | partial | partial | E103 (`contain`) | th:css_css-will-change, ref:css_css-will-change, ref:css_css-contain | th 0/2, ref 7/12, ref 131/175 | `css contain no will-change: transform`; `contain`, `container-type` yes — beyond C++ |
| C35 | Multi-column | no | done | — | ref:css_css-multicol, crash:css_css-multicol | ref 56/79, crash 154/155 | beyond C++: `css multicol yes` for all (`layout/src/multicol.rs`) |
| C36 | CSS animations (`animation-*`, `@keyframes`) | yes | partial | later | th:css_css-animations, ref:css_css-animations, crash:css_css-animations | th 8/19, ref 2/6, crash 17/17 | `css anim no animation-play-state: paused`; timeline/range/composition no (C++ no too) |
| C37 | CSS transitions | yes | partial | later | th:css_css-transitions, ref:css_css-transitions | th 4/21, ref 2/3 | `css transition no -webkit-transition: …`, `no transition-behavior` |
| C38 | Paged media / fragmentation (`break-*`, `orphans`, `@page`) | no | none | later | ref:css_css-break, crash:css_css-page | ref 12/34, crash 11/11 | `css break no` for all five probes (no print pipeline, same as C++) |
| C39 | CSS Shapes | no | done | — | ref:css_css-shapes | ref 6/13 | beyond C++: `css shapes yes shape-outside: circle(50%)`, used in `layout/src/block.rs` |
| C40 | Anchor positioning / view transitions | no | partial | later | ref:css_css-anchor-position, ref:css_css-view-transitions | ref 6/8, ref 3/5 | beyond C++: `css anchor yes anchor-name`, `position-anchor`, `position-try-fallbacks`; `no view-transition-name` |
| C41 | Scroll-driven animations | no | none | later | ref:scroll-animations, crash:scroll-animations | ref 0/1, crash 10/10 | `css anim no animation-timeline: scroll()`, `no animation-range: entry` |
| C42 | CSS Houdini / Typed OM / `@property` | no | partial | later | ref:css_css-typed-om, ref:css_css-properties-values-api, ref:css_css-paint-api | ref 0/0, ref 1/1, ref 0/4 | `global CSS object`, `global CSSStyleValue undefined` (rs parses `@property`, A8) |
| C43 | CSS-wide keywords, `all` | yes | done | — | th:css_css-cascade, ref:css_css-cascade | th 3/9, ref 7/11 | `css wide yes` incl. `revert-layer`, `revert-rule` (E205) |
| C44 | Units (length, angle, time, resolution) | yes | done | — | th:css_css-values, ref:css_css-values | th 12/32, ref 35/69 | Epic 107 closed it; the reason before, with the probe lines updated: `css units yes width: 1pt`, `1pc`, `1cm`, `1mm`, `1in`, `1Q`, `1ex`, `1ch`, `1dvh`, `1svh`, `1lh` (`style/src/properties.rs` `as_length`: px/%/em/rem/vw/vh/vmin/vmax/cq* only); `media true (min-resolution: 96dpi)` |
| C45 | Math functions `calc`/`min`/`max`/`clamp` (+ `round`, `mod`, trig) | yes | done | — | th:css_css-values | th 12/32 | `css math yes` for all |
| C46 | Custom properties `var()` | yes | done | — | th:css_css-variables, th:css_css-variables-1_dev_basic, ref:css_css-variables | th 6/16, th 2/4, ref 58/86 | `style/src/properties.rs` `substitute_vars`; `--*` always supported by `@supports` |
| C47 | `env()` | no | done | — | th:css_css-values | th 12/32 | beyond C++: `css math yes width: env(safe-area-inset-top, 1px)` (fallback honored) |
| C48 | CSS nesting | yes | done | — | th:css_css-nesting, ref:css_css-nesting | th 5/6, ref 3/7 | `at-rule nesting applied` |
| C49 | SVG presentation properties as CSS (`fill`, `stroke*`, `stop-*`, `marker-*` …) | yes | partial | later | ref:css_fill-stroke, ref:svg | ref 0/0, ref 75/177 | `css svgprops no` for all 28 probes: paint reads them from attributes / inline `style` only (`paint/src/display.rs` `SvgCtx::inherit`), so stylesheet rules do not reach SVG |
| C50 | Obsolete CSS (§Obsolete CSS): `-webkit-` aliases (flex, transform, transition, `-webkit-background-clip`, `-webkit-text-fill-color`) | yes | partial | later | — | — | `css webkit no` for all 15 flex probes, `css transform no -webkit-transform`, `css transition no -webkit-transition`; `css background yes -webkit-background-clip: text`; `-webkit-line-clamp` yes |
| C51 | Other legacy/modern (`zoom`, `text-size-adjust`, `field-sizing`, `interpolate-size`) | no | none | later | — | — | `css misc no` for all six probes |

## Selectors (§Selectors, §Selector caveats)

| # | Area | C++ | rs | Epic | WPT lists | Pass | Reason / notes |
|---|------|-----|----|------|-----------|------|----------------|
| S1 | Type, universal, class, id, attribute (incl. `i`/`s` flags), combinators | yes | done | — | th:css_selectors, th:css_selectors-3_dev_basic, ref:css_selectors | th 1/1, th 38/42, ref 58/81 | every probe `selector match` |
| S2 | Structural pseudo-classes (`:nth-*`, `:first-*`, `:only-*`, `:empty`, `:root`, `:scope`, `of S`) | yes | done | — | th:css_selectors-4_dev_basic | th 21/27 | every probe `match` |
| S3 | Logical: `:not()`, `:is()`, `:where()`, `:has()` | partial (no `:has`) | partial | later | th:css_selectors-4_dev_basic | th 21/27 | `selector throws p:not(.a, .zzz) + p` (`:not` takes one compound, `css/src/selector.rs`); `:has` matches — beyond C++ |
| S4 | Linguistic `:lang()`, `:dir()` | partial | partial | later | th:css_selectors | th 1/1 | `selector match p:dir(ltr)` |
| S5 | Location / user action (`:link`, `:any-link`, `:visited`, `:target`, `:hover`, `:active`, `:focus*`) | partial | partial | later | th:css_selectors, ref:focus, crash:focus | th 1/1, ref 1/2, crash 2/2 | `:link`/`:any-link` match; `:hover`/`:active`/`:focus`/`:focus-visible`/`:focus-within`/`:target` exist in `PseudoClass` (window shell); no `:visited` variant |
| S6 | Input pseudo-classes | partial | partial | later | th:css_selectors, ref:html_semantics_forms_the-input-element | th 1/1, ref 15/16 | `:enabled`/`:disabled`/`:checked`/`:placeholder-shown`/`:required`/`:valid`/`:out-of-range`/`:read-only` match; `selector nomatch input:in-range` (range input), `nomatch :indeterminate`, `nomatch :user-invalid` |
| S7 | `:defined`, `:host`, `::slotted()` | yes | partial | later | th:css_shadow_basic, th:css_css-shadow, ref:css_css-shadow | th 14/22, th 0/0, ref 23/48 | `::slotted` and `:host` in `css/src/parser.rs`; `selector nomatch :defined` (no variant in `PseudoClass`) |
| S8 | Pseudo-elements `::before`, `::after`, `::first-letter`, `::first-line`, `::marker`, `::placeholder`, `::selection` | partial | partial | later | th:css_css-pseudo, ref:css_css-pseudo, crash:css_css-pseudo | th 2/2, ref 63/96, crash 21/21 | E101-M2: `::selection` `color` / `background-color` (top-level rules, plain colours); `selector throws p::first-line`; `::marker`/`::placeholder` style — beyond C++ |
| S9 | `:modal`, `:popover-open`, `:open`, `:fullscreen` | no | partial | later | th:css_selectors | th 1/1 | `PopoverOpen` variant exists; `:modal`/`:open`/`:fullscreen` have none |

## @-rules (§@-rules)

| # | Area | C++ | rs | Epic | WPT lists | Pass | Reason / notes |
|---|------|-----|----|------|-----------|------|----------------|
| A1 | `@import` | yes | partial | later | th:css_css-cascade, ref:css_css-cascade | th 3/9, ref 7/11 | `at-rule import applied`; `css/src/lib.rs` test "@import still skipped" — imported sheets are never fetched |
| A2 | `@media`, `@supports` | yes | done | — | th:css_css-conditional, ref:css_css-conditional | th 0/0, ref 36/75 | `at-rule media applied`, `at-rule supports applied` |
| A3 | `@font-face` | yes (no `font-display`) | partial | later | th:css_css-fonts, ref:css_css-fonts | th 4/10, ref 79/107 | TTF/OTF load (E6-M2, `paint/src/lib.rs`); WOFF/WOFF2 skipped ("fontdue can't read") |
| A4 | `@keyframes` | yes | done | — | th:css_css-animations | th 8/19 | captured in `css/src/parser.rs`, applied in `style/src` |
| A5 | `@namespace` | yes | none | later | ref:css_css-namespaces | ref 3/8 | `at-rule namespace ignored` (no `namespace` in `css/src/parser.rs`) |
| A6 | `@charset` | yes | done | — | ref:encoding | ref 1/1 | `@charset` at byte 0, then the document encoding (`decode_subresource`, E98-M2) |
| A7 | `@counter-style` | no (stub) | done | — | ref:css_css-counter-styles | ref 10/34 | beyond C++: captured (E42-M3, `css/src/parser.rs`) and used by `style/src/counters.rs` |
| A8 | `@layer`, `@container`, `@scope`, `@property` | no | partial | later | ref:css_css-cascade, ref:css_css-contain, ref:css_css-properties-values-api | ref 7/11, ref 131/175, ref 1/1 | beyond C++: `at-rule layer applied`, `at-rule scope applied`; `@container` handled in `style/src/container.rs`, also for scripts (E204); `@scope` with nearness, limits and nesting (E205); `@property` parsed only |
| A9 | `@page`, `@starting-style`, `@document`, other | no | none | later | crash:css_css-page | crash 11/11 | `at-rule starting ignored`, `at-rule document ignored`; no `"page"` in `css/src/parser.rs` |

## Media queries (§@media query features, §CSS — Media Queries rows)

| # | Area | C++ | rs | Epic | WPT lists | Pass | Reason / notes |
|---|------|-----|----|------|-----------|------|----------------|
| M1 | `width`/`height`/`aspect-ratio`/`orientation`/`resolution` (range syntax too) | yes | partial | later | th:css_mediaqueries, ref:css_mediaqueries | th 0/0, ref 7/8 | `media true (width >= 1px)`, `true (min-resolution: 1dppx)`; `media true (min-resolution: 96dpi)` |
| M2 | `device-width`/`device-height`/`device-aspect-ratio` | yes | done | — | th:css_mediaqueries | th 0/0 | Epic 107 closed it; the reason before, with the probe lines updated: `media true (min-device-width: 1px)`, `false (min-device-aspect-ratio: 1/100)` |
| M3 | `color`, `color-index`, `monochrome`, `grid`, `scan` | yes | done | — | th:css_mediaqueries | th 0/0 | Epic 107 closed it; the reason before, with the probe lines updated: `media true (color)`, `false (color-index: 0)`, `false (monochrome: 0)`, `false (grid: 0)` |
| M4 | `hover`/`pointer` and `any-*` | yes (hard-coded) | partial | later | th:css_mediaqueries | th 0/0 | `media true (hover: hover)`, `true (pointer: fine)`; `false (any-hover: hover)`, `false (any-pointer: fine)` |
| M5 | `update`, `overflow-block/inline`, `scripting`, `display-mode` | yes (hard-coded) | done | — | th:css_mediaqueries | th 0/0 | Epic 107 closed it; the reason before, with the probe lines updated: `media true (update: fast)`, `false (scripting: enabled)`, `false (display-mode: browser)`, `false (overflow-block: scroll)` |
| M6 | `prefers-*`, `forced-colors`, `dynamic-range`, `color-gamut` | no | partial | later | th:css_mediaqueries | th 0/0 | beyond C++: `media true (prefers-color-scheme: light)`, `(prefers-reduced-motion: …)`, `(prefers-contrast: …)`; `false (forced-colors: none)`, `false (color-gamut: srgb)` |
| M7 | Media types (`all`, `screen`, `print`, `not`) | yes | done | — | th:css_mediaqueries | th 0/0 | `media true screen`, `true all`, `true not print` |

## Cross-origin script API access (§Cross-origin script API accessSection)

| # | Area | C++ | rs | Epic | WPT lists | Pass | Reason / notes |
|---|------|-----|----|------|-----------|------|----------------|
| X0 | `Window.focus/blur/postMessage/frames/length/top/location`, `Location.replace/href` across origins | yes | partial | later | th:html_postmessage | th 27/32 | a realm per frame; cross-origin windows are proxies with the safe members (`js/src/frames.js`); shortcut: no WindowProxy identity across navigation, `Location` cross-origin only `href =` / `replace()` |

## HTTP (§HTTP: CORS, X-Frame-Options, X-Content-Type-Options, CSP)

| # | Area | C++ | rs | Epic | WPT lists | Pass | Reason / notes |
|---|------|-----|----|------|-----------|------|----------------|
| P1 | CORS response headers (`Access-Control-Allow-*`, `-Expose-Headers`) | yes | partial | later | th:cors | th 10/13 | same-origin / `Access-Control-Allow-Origin` check and preflight in `js/src/dom/fetch.js` (E98-M5); shortcut: no preflight cache |
| P2 | CORS request headers and preflight (`OPTIONS`) | yes | partial | later | th:cors | th 10/13 | preflight (`OPTIONS`, `Access-Control-Request-*`) for `fetch` / XHR in `js/src/dom/fetch.js` (E98-M5); shortcut: no preflight cache |
| P3 | `X-Frame-Options` / `frame-ancestors` | yes | partial | later | th:x-frame-options, th:frame-ancestors | th 0/5, th 0/11 | `net/src/framing.rs` + `paint/src/frames.rs` `may_embed` (two copies): `DENY`, `SAMEORIGIN`, `frame-ancestors`; the two lists not remeasured after E99-M3 |
| P4 | `X-Content-Type-Options: nosniff` | yes | done | — | th:xhr_basic | th 106/141 | scripts need a JavaScript MIME type and stylesheets `text/css` under `nosniff` (`Resource::headers`, E102-M5) |
| P5 | CSP directives (`default-src`, `script-src`, `style-src`, `img-src` …) and sources (`'self'`, nonce, hash …) | yes | done | — | th:csp, ref:content-security-policy | th 44/76, ref 1/1 | header and `<meta>` policies (`net/src/csp.rs`, E102-M5): no `csp inline-script ran` / `csp inline-style` line under `script-src 'none'; style-src 'none'` (both blocked); shortcut: no `strict-dynamic`, `-elem`/`-attr`, reporting |
| P6 | Cookies | yes | done | — | th:cookies | th 4/4 | cookie jar in `net/src`; `HttpOnly` hidden from `document.cookie`, `Secure` only from secure origins, `SameSite` on cross-site `fetch` / XHR (E102-M5); shortcut: no public-suffix list |
| P7 | Mixed content, referrer policy, secure contexts | yes | partial | later | th:mixed-content, th:referrer-policy | th 2/7, th 2/17 | `member window.isSecureContext boolean`; referrer policy: request `referrerPolicy` and `<meta name=referrer>` in `js/src/dom/fetch.js` (E98), no `Referrer-Policy` header; no mixed-content blocking |

## SVG (§SVG)

| # | Area | C++ | rs | Epic | WPT lists | Pass | Reason / notes |
|---|------|-----|----|------|-----------|------|----------------|
| G1 | Structure: `svg`, `g`, `defs`, `use`, `symbol`, `image`, `a` | yes | done | — | ref:svg, crash:svg | ref 75/177, crash 38/38 | `paint/src/display.rs` `walk_svg` arms; SVG as `<img>`/background too (E90) |
| G2 | `switch` | yes | none | later | ref:svg | ref 75/177 | no `switch` arm in `paint/src/display.rs` `walk_svg`; children not drawn |
| G3 | Shapes `rect`, `circle`, `ellipse`, `line`, `polyline`, `polygon`, `path` | yes | done | — | ref:svg | ref 75/177 | `build_shape` in `paint/src/display.rs` |
| G4 | Text `text`, `tspan` (+ `textPath`) | yes | done | — | ref:svg | ref 75/177 | `emit_svg_text`; `textPath` beyond C++ |
| G5 | Paint servers `linearGradient`, `radialGradient`, `stop`, `pattern` | partial (no `pattern`) | done | — | ref:svg | ref 75/177 | `pattern` beyond C++ (E38-M2) |
| G6 | `clipPath`, `mask`, `marker` | yes | done | — | ref:css_css-masking, ref:svg | ref 62/174, ref 75/177 | E38-M3, E55-M2/M3 |
| G7 | `script`, `style` inside SVG | yes | partial | later | th:svg_interact | th 0/0 | `<style>` rules do not reach SVG paint (C49) |
| G8 | Filter primitives (`feGaussianBlur` + 9 others) | yes | done | — | th:css_filter-effects, ref:css_filter-effects | th 0/1, ref 81/131 | `paint/src/svg_filter.rs` (E100-M2): blur, offset, flood, colour matrix, component transfer, blend, composite, merge, morphology, drop shadow, turbulence, displacement map, image, tile, convolve, lighting; `css effects yes filter: url(#f)` |
| G9 | SMIL `animate`, `animateTransform`, `animateMotion`, `mpath`, `set` | yes | partial | later | ref:svg, ref:svg_animations, th:svg_animations | ref 75/177, ref 4/16, th 2/273 | `paint/src/smil.rs` (E100-M3): `animate`, `set`, `animateTransform`, `animateMotion` / `mpath` at the render clock; no script API (`setCurrentTime`, `beginElement`, `animVal`) or event-based `begin` |
| G10 | `foreignObject` | partial | none | later | ref:svg | ref 75/177 | no `foreignObject` arm in `walk_svg` |
| G11 | SVG DOM (`SVG*Element`, `getBBox`, `getTotalLength`, `createSVG*`, animated values) | partial | partial | later | th:svg_types, th:svg_interact | th 0/6, th 0/0 | `member r.getBBox undefined`, `path.getTotalLength undefined`, `svg.viewBox undefined`, `r.namespaceURI undefined`; `member d.createElementNS function` |

## Additional Supported APIs (§Additional Supported APIs and its subsections)

| # | Area | C++ | rs | Epic | WPT lists | Pass | Reason / notes |
|---|------|-----|----|------|-----------|------|----------------|
| X1 | XMLHttpRequest | yes | done | — | th:xhr_basic, th:xhr_single_thread | th 106/141, th 0/0 | JS shim `js/src/dom/xhr.js` (E98-M5): async and sync, `responseType`, `upload`, `timeout`, progress events; `member newXMLHttpRequest().responseType string`, `…upload object`, `…timeout number` |
| X2 | EventSource | yes | done | — | th:eventsource | th 41/46 | `global EventSource function` (`net/src/sse.rs`, E102-M3) |
| X3 | Blob, File, FileReader, FormData | yes | done | — | th:fileAPI, ref:FileAPI, crash:FileAPI | th 5/6, ref 1/1, crash 1/1 | `global FormData function`, `global Blob function`, `global File function`, `global FileReader function`, `global URL.createObjectURL function`, `tag input.files object` (E98-M4) |
| X4 | Geolocation | yes | none | later | th:geolocation | th 0/1 | `global navigator.geolocation undefined` |
| X5 | AbortController & AbortSignal | yes | done | — | th:dom_abort | th 2/5 | `member AbortSignal.abort function`, `AbortSignal.timeout function`, `AbortSignal.any function`, `newAbortController().signal.throwIfAborted function` (E98-M5) |
| X6 | Fetch API (`fetch`, `Headers`, `Request`, `Response`, Body) | yes | done | — | th:fetch_basic, ref:fetch, crash:fetch | th 44/61, ref 7/7, crash 2/3 | `global Headers function`, `global Request function`, `global Response function` (`js/src/dom/fetch.js`, E98-M5); `Response.body` is a minimal lockable object, not a `ReadableStream` (X9) |
| X7 | URL & URLSearchParams | partial | partial | later | th:url | th 6/11 | `global URL function`, `.searchParams`/`.origin` work; `global URL.canParse undefined`, `member newURLSearchParams('a=1').sort undefined`, `.size undefined` |
| X8 | Encoding: TextEncoder / TextDecoder | yes | done | — | ref:encoding, crash:encoding | ref 1/1, crash 0/0 | `global TextEncoder function`, `global TextDecoder function` (`js/src/dom/encoding.rs`, E98-M3) |
| X9 | Streams (`ReadableStream`, readers, strategies) | partial | none | later | th:streams, crash:streams | th 0/13, crash 2/3 | `global ReadableStream undefined`, `global CountQueuingStrategy undefined` |
| X10 | CSP API surface (`SecurityPolicyViolationEvent`, enforcement) | yes | done | — | th:csp | th 44/76 | see P5; `global SecurityPolicyViolationEvent function` |
| X11 | WebGL 1/2 | flag | none | — | crash:webgl | crash 1/1 | non-goal; see B4 |
| X12 | Performance | yes | partial | later | — | — | see D26 |
| X13 | Crypto (`getRandomValues`, `randomUUID`; `subtle` flagged) | yes | partial | — (subtle: B15) | th:webcrypto | th 2/93 | `getRandomValues`, `randomUUID` in every build; `subtle` with feature `webcrypto` (B15); see D27 |
| X14 | Forms runtime, Selection/editing, Range edge cases, Canvas 2D details | yes | partial | later | th:html_textfieldselection, th:selection, crash:editing, th:2dcontext | th 9/11, th 11/51, crash 119/119, th 589/634 | see H9, D6, D7, D8, D23 |
| X15 | Inspector / Debugger / Profiler / memory APIs, console | partial | partial | — | — | — | `console.log`/`error`/`assert`/`table` present; `member console.time function`, `member console.trace function`; CDP without Debugger / Profiler (B19) |
| X16 | Pointer / keyboard / touch / drag events, animation / transition events | yes | partial | E101 | th:touch_events, th:uievents_wheel, crash:pointerevents | th 1/1, th 1/1, crash 0/0 | see V3, V4, V8; E179: drag and drop with the mouse, within the page |
| X17 | ECMAScript engine (Escargot vs Boa) | yes | partial | later | — | — | Boa: `member FinalizationRegistry throws`; modern builtins present (`Promise.withResolvers function`, `Array.prototype.findLast function`) |
| X18 | JavaScript Intl & locale | yes | partial | later | — | — | with feature `intl` (B16); default build: 40 languages (E172) |
| X19 | Media additional details (`HTMLMediaElement` runtime) | yes | none | — | th:html_media_muted | th 0/1 | non-goal (playback); see D19 |
| X20 | Clipboard (`navigator.clipboard`, `ClipboardEvent`) | partial | done | — | th:clipboard_apis | th 1/1 | E101-M3: Ctrl+C / X / V in the window, `copy` / `cut` / `paste` with `clipboardData` (`text/plain`), `navigator.clipboard.readText` / `writeText`; the system clipboard through `wl-copy` / `xclip` / `xsel` when on PATH, in-memory otherwise; no `read` / `write`, `items`, `files` |
| X21 | `requestIdleCallback`, `atob`/`btoa`, `reportError`, `structuredClone` | yes | partial | later | th:html_basic | th 179/568 | `global requestIdleCallback function`; `global structuredClone function`, `global atob function`, `global btoa function` (E98) |

## Web Device API (§Web Device API)

| # | Area | C++ | rs | Epic | WPT lists | Pass | Reason / notes |
|---|------|-----|----|------|-----------|------|----------------|
| W1 | `window.tizen` (Application, MessagePort …) | flag (Tizen) | none | — | — | — | non-goal (Tizen port); `global tizen undefined` |

## Accessible Rich Internet Applications (§WAI-ARIA)

| # | Area | C++ | rs | Epic | WPT lists | Pass | Reason / notes |
|---|------|-----|----|------|-----------|------|----------------|
| R1 | `aria-label`, `aria-labelledby`, `aria-describedby`, `aria-hidden` (attribute level, feeds TTS name) | yes | partial | later | — | — | read by the accessibility tree (E105-M5: roles, names, states; `starfish ax-tree`); no TTS consumer; `member p.role null`, `member p.ariaLabel null` (same as C++) |

## Web Speech APIs (§Web Speech APIs)

| # | Area | C++ | rs | Epic | WPT lists | Pass | Reason / notes |
|---|------|-----|----|------|-----------|------|----------------|
| T1 | `SpeechSynthesis*` | yes (x86_64) | none | later | — | — | `global speechSynthesis undefined`, `global SpeechSynthesisUtterance undefined` |

## WebRTC (§WebRTC)

| # | Area | C++ | rs | Epic | WPT lists | Pass | Reason / notes |
|---|------|-----|----|------|-----------|------|----------------|
| RT1 | `RTCPeerConnection` etc., `getUserMedia` | flag | none | — | th:webrtc, th:mediacapture-streams, th:mediacapture-fromelement | th 1/1, th 1/4, th 0/2 | non-goal; `global RTCPeerConnection undefined`, `global navigator.mediaDevices undefined` |

## WebAudio (§WebAudio)

| # | Area | C++ | rs | Epic | WPT lists | Pass | Reason / notes |
|---|------|-----|----|------|-----------|------|----------------|
| WA1 | `AudioContext`, nodes, `decodeAudioData`, AudioWorklet | yes (x86_64) | none | — | th:webaudio_* (31 lists), crash:webaudio_* | — | non-goal; `global AudioContext undefined`, `global OfflineAudioContext undefined` |

## WebSocket (§WebSocket, §Final cleanup)

| # | Area | C++ | rs | Epic | WPT lists | Pass | Reason / notes |
|---|------|-----|----|------|-----------|------|----------------|
| WS1 | `WebSocket` | yes | done | — | th:websocket | th 197/261 | `global WebSocket function` (`net/src/websocket.rs`, E102-M2); `wss:` to the WPT server needs its CA (`STARFISH_WPT_CA`) |
| WS2 | Final-cleanup gaps (`BroadcastChannel`, `URLPattern`, `Compression/DecompressionStream`, File System Access, `navigator.storage`, `Notification`, `caches`) | no | none | — (C++ none too) | crash:web-locks, th:permissions | crash 0/1, th 0/1 | all `global … undefined`: `BroadcastChannel`, `URLPattern`, `CompressionStream`, `showOpenFilePicker`, `navigator.storage`, `Notification`, `caches` |
| WS3 | Final-cleanup member gaps (`Event.composedPath`, `composed`, `HTMLFormElement.requestSubmit`, `Node.getRootNode`) | partial | partial | later | th:dom_basic | th 80/179 | `member newEvent('x').composedPath function`, `member newEvent('x').composed boolean`, `tag form.requestSubmit function`, `member p.getRootNode function` |

## Lists not covered by a Spec.md row

Kept here so E97-M7 can place every C++ list (with their same-named
`crash:` lists): th:battery_status, th:css_css-easing, th:css_css-syntax,
th:css_css21_dev_basic, th:css_css-color-adjust_dev_basic,
th:css_css-flexbox-1_dev_basic, ref:css_css-exclusions, ref:css_css-highlight-api,
ref:css_css-image-animation, ref:css_css-layout-api, ref:css_css-rhythm,
ref:css_css-ruby, ref:css_css-syntax, ref:css_css-viewport, ref:css_motion,
ref:mathml, ref:scroll-to-text-fragment, ref:service-workers, ref:trusted-types,
crash:domxpath, crash:navigation-api, crash:html (ref:html, H-rows).
`secure_contexts.res` was added after `bfb7295` and is not listed.

## Summary

Counted over the rows above (E97-M6, rs `bc76419`):

| rs state | rows |
|----------|------|
| done | 35 |
| partial | 96 |
| none | 68 |
| **total** | **199** |
