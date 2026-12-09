# Compatibility with C++ starfish — `docs/PARITY.md`

Reference: **`bwikbs/starfish bfb7295`** (2026-12-09), file `docs/Spec.md`
(4,071 lines; build-flag table at lines 33–72). Spec.md is not copied into this
repository; each row below cites its section (`§`) instead. WPT list names are
the C++ `tool/wpt/{testharness,reftest,crashtest}_lists/<name>.res` files at
the same commit, written `th:`, `ref:` and `crash:`.

rs state was decided on starfish-rs `bc76419` (Epic 96 done) by code search and
by the probe pages in `tools/parity/probes/`. `tools/parity/run.sh` renders each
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
- **Epic**: the epic of the Epic 97–106 plan that owns the gap; `—` when done or
  out of scope per the plan's non-goals (GPU/WebGL/WebGPU, WebRTC, WebAudio,
  real media playback and MSE, Shared/Service Workers, WebAssembly, Tizen
  ports); `unassigned` when no planned epic owns the gap (for E97-M7 to place).
- **WPT lists**: a `crash:` list belongs to the row that cites the `th:` or
  `ref:` list of the same name; rows name `crash:` only when there is none.
- **Pass**: pass rate of the WPT list(s); `—` until E97-M7.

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
| B1 | Compile-time feature gates (canvas, multimedia, workers, IDB, WebSocket, TTS, animation, `-webkit-` aliases, obsolete spec …) | yes | none | E104 | — | — | `crates/*/Cargo.toml`: no `[features]` table; every rs feature is always built |
| B2 | Canvas (`STARFISH_ENABLE_CANVAS`) | yes | partial | E100 | th:2dcontext | — | see D8 |
| B3 | Multimedia `<video>`/`<audio>`/`<track>` (`MULTIMEDIA`, ffmpeg, ESPP, tcore) | yes | partial | — | th:html_media_muted | — | non-goal (real playback/MSE); rs draws poster/placeholder only (`layout/src/boxtree.rs` Media box) |
| B4 | WebGL (`WEBGL=1`) | flag | none | — | crash:webgl | — | non-goal; `member d.createElement('canvas').getContext('webgl') null` |
| B5 | Workers (`WORKER`, `SHARED_WORKER`, `SERVICE_WORKER`) | flag | none | E102 (dedicated); — (shared/service) | th:worker, th:serviceworker | — | `global Worker undefined`, `global SharedWorker undefined` |
| B6 | IndexedDB (`IDB=1`) | flag | none | E106 | th:indexeddb | — | `global indexedDB undefined` |
| B7 | WebRTC / WebAudio / AudioWorklet | flag / yes / flag | none | — | th:webrtc, th:webaudio_* | — | non-goal; `global RTCPeerConnection undefined`, `global AudioContext undefined` |
| B8 | WebSocket (`STARFISH_ENABLE_WEBSOCKET`) | yes | none | E102 | th:websocket | — | `global WebSocket undefined` (WS1) |
| B9 | Web Speech TTS (`STARFISH_ENABLE_TTS`) | yes | none | unassigned | — | — | `global speechSynthesis undefined` (T1) |
| B10 | A11y touch exploration, legacy touch APIs | yes / flag | none | unassigned | th:touch_events | — | `global TouchEvent undefined`; no touch input path in `cli/src/window.rs` |
| B11 | CSS transitions & animations (`STARFISH_ENABLE_ANIMATION`) | yes | partial | E100 | th:css_css-animations, th:css_css-transitions | — | see C36–C37; Web Animations entry points none (D20) |
| B12 | CSS `-webkit-` aliases | yes | partial | unassigned | — | — | see C50 |
| B13 | Obsolete spec (`STARFISH_ENABLE_OBSOLETE_SPEC`) | yes | none | unassigned | — | — | `member window.event undefined` (O1) |
| B14 | WebAssembly (`ENABLE_WASM`) | flag | none | — | — | — | non-goal; `global WebAssembly undefined` |
| B15 | WebCrypto (`WEBCRYPTO=1`) | flag | none | E106 | th:webcrypto | — | `global crypto.subtle undefined` |
| B16 | `Intl` (`RUNTIME_ICU`) | yes | none | E106 | — | — | `global Intl undefined`; `member newDate(0).toLocaleDateString('ko-KR') throws` |
| B17 | Web Device API `window.tizen` | flag | none | — | — | — | non-goal (Tizen port); `global tizen undefined` |
| B18 | Headless paint / accurate headless layout | yes | done | — | — | — | `starfish render` is headless and lays out with real fonts (`cli/src/main.rs`) |
| B19 | CDP server (`STARFISH_ENABLE_CDP`) | flag | none | E105 | — | — | no CDP code in `crates/`; see X15 |

## Encoding Scheme (§Encoding Scheme)

| # | Area | C++ | rs | Epic | WPT lists | Pass | Reason / notes |
|---|------|-----|----|------|-----------|------|----------------|
| E1 | Document/CSS/JS encoding | UTF-8 only | partial | E98 | ref:encoding, crash:encoding | — | same as C++ (UTF-8); `encoding euc-kr not-decoded` (`<meta charset=euc-kr>` ignored) |

## HTML (§HTML, §Additional supported tags)

Rendering of most tags is solid in rs; the per-element IDL members are thin
because elements are generic objects (`global HTMLDivElement undefined`).

| # | Area | C++ | rs | Epic | WPT lists | Pass | Reason / notes |
|---|------|-----|----|------|-----------|------|----------------|
| H1 | Global attributes (`class`, `id`, `style`, `dir`, `lang`) | yes | partial | unassigned | th:html_basic, ref:html | — | attributes work (`selector match [lang=it]`); `member p.dir undefined`, `member p.lang undefined` |
| H2 | Document metadata: `html`, `head`, `body`, `base`, `title`, `meta` | yes | partial | unassigned | th:html_basic | — | `<base href>` works (E90/E93, `tag base.href string`); `tag title.text undefined`, `tag meta.content null` (should be `"b"`) |
| H3 | `link rel=stylesheet`, `style` (with `media`) | yes | partial | unassigned | th:html_basic | — | sheets load and apply; `tag link.sheet undefined`, `tag style.sheet undefined` |
| H4 | `script` (`src`, inline, script-inserted) | yes | done | — | th:html_basic | — | `tag script.src string`; E95-M6 runs script-inserted scripts; `charset` attr ignored like C++ |
| H5 | Sections, grouping, text-level (`h1–h6`, `p`, `div`, `span`, `br`, `pre`, `hr`, `strong`, `b`, `i`, `u`, `s`, `mark`, `dfn`, `q`, `blockquote`, `ins`, `del`, `data`, `font`) | yes | partial | unassigned | ref:html, ref:css_CSS2 | — | all render (UA sheet `style/src/ua.rs`, `font` hints `style/src/hints.rs`); `tag h1.align undefined`, `tag font.color undefined`, `tag q.cite undefined`, `tag data.value undefined` |
| H6 | Lists `ul`, `ol`, `li`, `dl`, `dt`, `dd` | yes | partial | unassigned | th:css_css-lists, ref:css_css-lists | — | markers render (E91/E93); `tag ol.start undefined`, `tag li.value undefined` |
| H7 | `img` (`src`, `width`, `height`, `alt`; png/jpg/bmp), `map`/`area` | yes | partial | unassigned | th:html_basic, ref:html | — | images, `srcset`/`<picture>` (`layout/src/responsive.rs`) render; `tag img.naturalWidth undefined`, `tag img.complete undefined`, `tag map.areas undefined` |
| H8 | Tables `table`…`td`/`th`, `caption`, `col`, `colgroup` | yes | partial | unassigned | th:css_css-tables, ref:css_css-tables | — | layout in `layout/src/table.rs`; `tag table.rows undefined`, `tag table.insertRow undefined`, `tag tr.cells undefined`, `tag td.colSpan undefined` |
| H9 | Forms `form`, `input` (text…time, range), `button`, `select`, `option`, `optgroup`, `textarea`, `label`, `output`, `fieldset`, `legend` | yes | partial | E101 (select popup); rest unassigned | th:html_textfieldselection, ref:html_semantics_forms_the-input-element, ref:css_css-forms | — | controls render and edit (E83–E84), `tag input.value string`, `tag form.elements object`, `tag input.checkValidity function`; `tag select.options undefined`, `tag form.submit undefined`, `tag input.setSelectionRange undefined`, `tag label.control undefined`, `tag output.value undefined` |
| H10 | `canvas` | yes | partial | E100 | th:2dcontext | — | `tag canvas.getContext function`; see D8 |
| H11 | `video`, `audio`, `source`, `track` | yes | partial | — | th:html_media_muted, ref:webvtt | — | non-goal (playback); poster/placeholder box only; `tag video.play undefined`, `tag audio.paused undefined`, `tag track.track undefined` |
| H12 | `object`, `param`, `embed` | yes | partial | E99 | ref:html | — | bordered placeholder box (`layout/src/boxtree.rs` Embed); `tag object.data undefined`, `tag param.value undefined` |
| H13 | `iframe` (`src`, `allowfullscreen`, `allow`) | yes | partial | E99 | th:html_basic, th:html_postmessage, th:frame-ancestors | — | placeholder box only (E61-M2); `tag iframe.contentWindow undefined`, `tag iframe.contentDocument undefined` |
| H14 | `dialog` | partial | partial | unassigned | ref:html | — | UA style for `dialog[open]`; `tag dialog.showModal undefined` |
| H15 | `details` / `summary` | yes | partial | unassigned | th:html_details | — | disclosure rendering (`layout/src/boxtree.rs`); `tag details.open undefined` |
| H16 | `template`, `slot` (declarative shadow DOM) | yes | partial | unassigned | th:shadow_dom_basic, ref:shadow-dom | — | `tag template.content object`, `tag slot.assignedNodes function`; `shadowRootMode` not checked by probe |
| H17 | DOCTYPE / document modes | HTML5 only | done | — | ref:html | — | rs also has quirks mode and `compatMode` (E90/E91; `member d.compatMode string`) — beyond C++ |
| H18 | XML MIME types parsed as HTML, CDATA | yes | none | unassigned | ref:xml, crash:xml | — | `member d.createCDATASection undefined`; no XML-document mode in `html/src` |

## DOM (§DOM)

| # | Area | C++ | rs | Epic | WPT lists | Pass | Reason / notes |
|---|------|-----|----|------|-----------|------|----------------|
| D1 | Interface objects on the global (`Comment`, `Attr`, `HTMLDivElement`, `DOMException`, `EventTarget` …) | yes | partial | unassigned | th:dom_basic, ref:dom | — | only `Node`, `Element`, `Document`, `Text`, `HTMLElement` are functions; `global Comment undefined`, `global DOMException undefined`, `global EventTarget undefined`, `global HTMLDivElement undefined` |
| D2 | Node / Element / ParentNode / ChildNode core | yes | partial | unassigned | th:dom_basic, crash:dom | — | tree, `closest`, `matches`, `before/after/append`, `insertAdjacentHTML`, `toggleAttribute`, `attachShadow` are functions; `member p.getRootNode undefined`, `member p.isEqualNode undefined`, `member p.normalize undefined`, `member p.replaceChildren undefined`, `member p.getAttributeNS undefined`, `member p.click undefined`, `member p.tabIndex undefined`, `member p.hidden undefined`, `member p.innerText undefined` |
| D3 | Document (create*, collections, state) | yes | partial | E98 (`characterSet`); rest unassigned | th:dom_basic, th:html_allcollection | — | `createElement`, `createRange`, `createTreeWalker`, `implementation.createHTMLDocument`, `cookie`, `styleSheets` present; `member d.createElementNS undefined`, `member d.createComment undefined`, `member d.createEvent undefined`, `member d.importNode undefined`, `member d.forms undefined`, `member d.all undefined`, `member d.readyState undefined`, `member d.write undefined`, `member d.characterSet undefined`, `member d.elementFromPoint undefined` |
| D4 | DOMTokenList, DOMStringMap, NamedNodeMap, HTMLCollection, NodeList | yes | partial | unassigned | th:dom_basic | — | `member p.classList object`, `member p.dataset object`, `member p.attributes object`; `member p.getAttributeNode undefined`, constructors undefined |
| D5 | Traversal: NodeIterator, TreeWalker, NodeFilter | yes | done | — | th:dom_basic | — | `global NodeIterator function`, `global TreeWalker function`, `global NodeFilter object` (E52-M2) |
| D6 | Range | yes | partial | E101 | th:dom_basic, th:selection | — | `global Range function`, `member d.createRange().extractContents function`; `member d.createRange().surroundContents undefined`, `member d.createRange().getBoundingClientRect undefined`, `global StaticRange undefined` |
| D7 | Selection | yes | none | E101 | th:selection, ref:selection, crash:selection | — | `global getSelection undefined`, `member window.getSelection undefined` |
| D8 | Canvas 2D (`CanvasRenderingContext2D` mixins, `ImageData`, `TextMetrics`, `Path2D`, `ImageBitmap`) | yes | partial | E100 | th:2dcontext | — | paths, fills, text, gradients, transforms, line dash, `drawImage` work (E20); `member …getImageData undefined`, `…createPattern undefined`, `…isPointInPath undefined`, `…arcTo undefined`, `…ellipse undefined`, `…roundRect undefined`, `…shadowBlur undefined`, `…globalCompositeOperation undefined`, `…toDataURL undefined`, `global Path2D undefined`, `global ImageData undefined` |
| D9 | CSSOM: `StyleSheet(List)`, `CSSStyleSheet`, `CSSRule` family, `CSSStyleDeclaration`, `MediaList` | yes | partial | unassigned | th:css_cssom, th:css_cssom_basic, ref:css_cssom | — | read-only `document.styleSheets`/`cssRules` (E52-M1, `cssom.rs`: no `insertRule`, no at-rule objects); `member p.style.setProperty function`; `global CSSStyleSheet undefined`, `global CSS undefined`, `at-rule cssRules.length 1` (sheet with 16 rules) |
| D10 | `MediaQueryList` / `matchMedia` | yes | partial | unassigned | th:css_mediaqueries | — | `global matchMedia function`; listeners are no-ops (`js/src/dom/media.rs`) |
| D11 | Geometry: `DOMMatrix`, `DOMPoint`, `DOMRect(List)`, `DOMQuad` | yes | partial | unassigned | th:css_cssom-view, th:css_cssom_view, ref:css_cssom-view | — | `member p.getBoundingClientRect function`, `member p.getClientRects function`; `global DOMMatrix undefined`, `global DOMRect undefined`, `global DOMPoint undefined` |
| D12 | Element/Window scrolling & view (`scrollTop`, `scrollTo`, `scrollIntoView`, `offset*`, `client*`) | yes | partial | unassigned | th:css_cssom-view, th:css_cssom-view-1_dev_basic | — | `member p.scrollTop number`, `member p.offsetWidth number`, `member window.scrollX number`; `member p.scrollIntoView undefined`, `member p.scrollTo undefined`, `member window.scrollTo undefined`, `member window.innerWidth undefined` |
| D13 | Shadow DOM: `ShadowRoot`, slots, `Slottable`, retargeting | yes | partial | unassigned | th:shadow_dom_basic, ref:shadow-dom, crash:shadow-dom | — | `member p.attachShadow function`, `member p.assignedSlot null` (present; not slotted); `global ShadowRoot undefined`, `member d.adoptedStyleSheets undefined` |
| D14 | Custom elements (`CustomElementRegistry`) | yes | partial | unassigned | th:custom-elements | — | `member customElements.define function`, `member customElements.whenDefined function`; `member customElements.upgrade undefined`, `member p.attachInternals undefined` |
| D15 | Observers: Mutation / Intersection / Resize | yes | done | — | th:intersection-observer, ref:intersection-observer, ref:resize-observer, crash:resize-observer | — | all three constructors are functions and deliver callbacks (E19-M3, E43-M1/M2); MutationObserver records are coarse (no `oldValue`, `observer.rs`) |
| D16 | `DOMParser`, `XMLSerializer`, `XMLDocument` | yes | partial | unassigned | th:dom_parsing_basic, crash:domparsing | — | `global DOMParser function`, `global XMLSerializer function`; `global XMLDocument undefined` |
| D17 | Window, Location, History, Screen, timers | yes | partial | E99 (`parent`/`top`/`frames`/`postMessage`); rest unassigned | th:html_basic, th:page_visibility_basic | — | `location.*`, `history.pushState`, timers, `requestAnimationFrame`, `queueMicrotask`, `structuredClone` present; `global self undefined`, `global screen undefined`, `global devicePixelRatio undefined`, `global open undefined`, `global alert undefined`, `member window.dispatchEvent undefined`, `member d.visibilityState undefined` |
| D18 | `FontFace` / `FontFaceSet` (`document.fonts`) | yes | none | unassigned | th:css_css-font-loading, ref:css_css-font-loading | — | `global FontFace undefined`, `global document.fonts undefined` (`@font-face` itself works, A3) |
| D19 | Media DOM: `HTMLMediaElement`, `TextTrack*`, `VTTCue`, `TimeRanges`, `MediaSource`, `SourceBuffer` | yes | none | — | th:media_source, th:html_media_muted, ref:webvtt | — | non-goal (playback/MSE); `global HTMLMediaElement undefined`, `global MediaSource undefined`, `global VTTCue undefined` |
| D20 | Web Animations (`Animation`, `Element.animate`, `getAnimations`) | yes | none | E100 | th:web-animations, ref:web-animations, crash:web-animations | — | `global Animation undefined`, `member p.animate undefined`, `global document.getAnimations undefined` |
| D21 | `MessageChannel` / `MessagePort` | yes | none | E99 | th:html_postmessage | — | `global MessageChannel undefined` |
| D22 | `Touch`, `TouchList` | yes | none | unassigned | th:touch_events | — | `global Touch undefined`, `global TouchList undefined` |
| D23 | `contentEditable`, `designMode`, `execCommand` | partial | none | E101 | crash:editing | — | `member p.contentEditable undefined`, `member d.designMode undefined`, `member d.execCommand undefined` |
| D24 | Storage (`localStorage`, `sessionStorage`) | yes | partial | E106 | th:webstorage | — | `global localStorage object`; in-memory per render, `global Storage undefined` (`js/src/dom/storage.rs`) |
| D25 | Fullscreen API | yes | none | unassigned | th:fullscreen, ref:fullscreen, crash:fullscreen | — | `member p.requestFullscreen undefined`, `member d.fullscreenElement undefined` |
| D26 | Performance (`performance`, `PerformanceEntry`) | yes | partial | unassigned | — | — | `global performance.now function`; `global performance.getEntries undefined`, `member performance.mark undefined` |
| D27 | Crypto (`getRandomValues`, `randomUUID`) | yes | done | — | — | — | `global crypto.getRandomValues function`, `global crypto.randomUUID function` (subtle: B15) |

## Events (§Events)

| # | Area | C++ | rs | Epic | WPT lists | Pass | Reason / notes |
|---|------|-----|----|------|-----------|------|----------------|
| V1 | `Event`, `EventTarget`, listeners, `on*` handlers | yes | partial | unassigned | th:dom_basic, crash:dom_events | — | `global Event function`, `window.addEventListener function`; `member newEvent('x').composedPath undefined`, `…stopImmediatePropagation undefined`, `…timeStamp undefined`, `member d.createEvent undefined`; bubbling is "optional cheap bubble" (`js/src/dom/event.rs`) |
| V2 | `CustomEvent` | yes | none | unassigned | th:dom_basic | — | `global CustomEvent undefined` |
| V3 | UI events: `UIEvent`, `MouseEvent`, `KeyboardEvent`, `FocusEvent`, `InputEvent`, `WheelEvent` | yes | partial | unassigned | th:uievents_wheel, crash:uievents | — | the window shell fires click/dblclick/mouse*/key*/focus*/input/change/submit/scroll; constructors `global MouseEvent undefined`, `global KeyboardEvent undefined`; no `wheel` dispatch (no `"wheel"` in `js/src`, `cli/src`) |
| V4 | `PointerEvent`, `TouchEvent` | yes | none | unassigned | th:touch_events, crash:pointerevents | — | `global PointerEvent undefined`, `global TouchEvent undefined`; no `pointer*`/`touch*` dispatch |
| V5 | `CompositionEvent` | yes | none | E101 | — | — | `global CompositionEvent undefined` |
| V6 | `ErrorEvent`, `PromiseRejectionEvent`, `ProgressEvent` | yes | none | unassigned | th:html_unhandled_promise_rejections, th:xhr_basic | — | `global ErrorEvent undefined`, `global PromiseRejectionEvent undefined`, `global ProgressEvent undefined`, `member window.onerror undefined` |
| V7 | `MessageEvent`, `StorageEvent`, `HashChangeEvent`, `PopStateEvent` | yes | partial | E99 (`MessageEvent`); rest unassigned | th:html_postmessage, th:webstorage | — | `hashchange`/`popstate` fire (`js/src/dom/navigation.rs`); all four constructors undefined |
| V8 | `AnimationEvent`, `TransitionEvent` | yes | none | E100 | th:css_css-animations, th:css_css-transitions | — | `global AnimationEvent undefined`; no `animation*`/`transition*` dispatch in `js/src`, `cli/src` |
| V9 | `ToggleEvent`, `CloseEvent`, `MediaQueryListEvent`, `SecurityPolicyViolationEvent` | yes | partial | E102 (CSP event); rest unassigned | th:html_details, th:csp | — | `toggle` fires on `details`; all four constructors undefined |

## Obsolete (§Obsolete)

| # | Area | C++ | rs | Epic | WPT lists | Pass | Reason / notes |
|---|------|-----|----|------|-----------|------|----------------|
| O1 | `Document.width`/`height`, `Window.event` | yes | none | unassigned | — | — | `member d.width undefined`, `member window.event undefined` |

## CSS (§CSS, CSS runtime-caveat subsections of §Additional Supported APIs)

Row values come from `css.html` (`css <group> yes|no <decl>`); "no" lists the
probed declarations that failed.

| # | Area | C++ | rs | Epic | WPT lists | Pass | Reason / notes |
|---|------|-----|----|------|-----------|------|----------------|
| C1 | Margin, padding | yes | done | — | th:css_css-box, ref:css_css-box | — | `css box yes` for all |
| C2 | Border (+ `border-image`, `border-radius`) | yes | partial | unassigned | th:css_css-borders, ref:css_css-borders, crash:css_css-borders | — | per-corner longhands missing: `css border no border-top-left-radius: 4px` |
| C3 | Logical properties (`border-block-*`, `margin-inline-*`, `inset-*`, `inline-size` …) | yes | partial | unassigned | th:css_css-logical, ref:css_css-logical | — | `css logical no inset: 1px` (shorthand); rest yes |
| C4 | Outline | yes | done | — | th:css_css-ui | — | `css outline yes` for all |
| C5 | `display` values | yes | partial | unassigned | th:css_css-display, ref:css_css-display, crash:css_css-display | — | `css display no display: list-item`, `…ruby`, `…-webkit-box`, `…math`; `contents`, `flow-root`, two-value forms yes |
| C6 | Position, `top/right/bottom/left`, `z-index` | yes | done | — | th:css_css-position, ref:css_css-position, crash:css_css-position | — | `css position yes` incl. `sticky` |
| C7 | Floats | yes | done | — | ref:css_CSS2 | — | `css float yes` |
| C8 | Flexbox | yes | partial | unassigned | th:css_css-flexbox, ref:css_css-flexbox, crash:css_css-flexbox | — | `css flex no order: 2`, `css flex no flex-flow: row wrap` (no `"order"`/`"flex-flow"` in `style/src`) |
| C9 | Box alignment, `gap` | yes | done | — | th:css_css-align, ref:css_css-align, ref:css_css-gaps | — | `css align yes` for all |
| C10 | Grid | yes | partial | unassigned | th:css_css-grid, ref:css_css-grid, crash:css_css-grid | — | `css grid no grid-template: …`, `grid-auto-rows`, `grid-auto-columns`, `grid-auto-flow: column` (only `dense` read), `grid-gap`, `grid: auto / 1fr`, `repeat(auto-fill, …)`; rs also parses `subgrid`/`masonry` |
| C11 | `direction`, `unicode-bidi`, writing modes | partial (no `writing-mode`) | done | — | th:css_css-writing-modes, ref:css_css-writing-modes | — | `css writing yes writing-mode: vertical-rl` and used in `layout/src/block.rs` — beyond C++ |
| C12 | Sizing: `width`/`height`/min/max, `box-sizing` | yes | partial | unassigned | th:css_css-sizing, ref:css_css-sizing, crash:css_css-sizing | — | `css sizing no width: fit-content`, `min-content`, `max-content`, `stretch` |
| C13 | `aspect-ratio` | yes | done | — | ref:css_css-sizing | — | `css sizing yes aspect-ratio: 16 / 9` |
| C14 | `line-height`, `vertical-align` | yes | done | — | th:css_css-inline, ref:css_css-inline | — | `css inline yes` (`text-box-trim` no, not in C++ either) |
| C15 | Overflow, `text-overflow`, line clamp | partial | done | — | th:css_css-overflow, ref:css_css-overflow | — | `css overflow yes overflow: clip`, `… line-clamp: 2`; `overflow-clip-margin` no (C++ no too) |
| C16 | Scroll module (`scroll-behavior`, snap, `scrollbar-*`, `overscroll-behavior`) | no | partial | unassigned | ref:css_css-scroll-snap, ref:css_css-scrollbars, ref:css_css-scroll-anchoring | — | beyond C++: `css scroll yes scroll-snap-type: x mandatory`, `scrollbar-width`; no `overscroll-behavior`, `overflow-anchor` |
| C17 | `visibility`, `content-visibility`, `opacity` | yes | done | — | th:css_css-display | — | `css visibility yes` for all |
| C18 | Generated content, counters, quotes | yes | partial | unassigned | th:css_css-content, ref:css_css-content, ref:css_css-counter-styles | — | `::before`/`::after` content works (`style/src/cascade.rs`; the probe's `content` lines are false negatives); `css content no counter-set: c 2` |
| C19 | Color values & functions | yes | partial | unassigned | th:css_css-color-3_dev_basic, th:css_css-color-4_dev_basic, ref:css_css-color | — | modern space syntax missing: `css color no color: rgb(1 2 3)`, `no color: rgb(1 2 3 / 50%)`, `no color: hsl(10 20% 30%)` (`css/src/color.rs` `parse_rgb` splits on commas); `lab`/`oklch`/`color-mix`/relative colors yes |
| C20 | `color-scheme`, forced colors | no | none | unassigned | th:css_css-color-adjust, ref:css_css-color-adjust | — | `css color no color-scheme: dark`, `no forced-color-adjust: none` |
| C21 | Background (+ `background-blend-mode`) | yes | partial | unassigned | th:css_css-backgrounds, th:css_css-backgrounds-3_dev_basic, ref:css_css-backgrounds | — | shorthand with position/size/repeat/attachment/origin yes; `css background no background-position-x: 1px` |
| C22 | Images: gradients, `image-set`, `object-fit`, `image-rendering` | yes | partial | unassigned | th:css_css-images, ref:css_css-images, crash:css_css-images | — | `css images no … cross-fade(…)`, `no image-orientation: none`; gradients incl. conic yes |
| C23 | Font properties | partial | partial | unassigned | th:css_css-fonts, ref:css_css-fonts, crash:css_css-fonts | — | `css font no font-size: 12pt` (absolute units, C44), `no font-stretch`, `font-synthesis`, `font-size-adjust`, `font-optical-sizing`; `font-feature-settings`/`font-variation-settings` yes — beyond C++ |
| C24 | Text (`text-align`, `white-space`, wrapping, breaking, spacing) | partial | partial | unassigned | th:css_css-text, ref:css_css-text, crash:css_css-text | — | `css text no text-align-last`, `white-space-collapse: preserve`, `line-break: strict`, `-webkit-text-fill-color`, `-webkit-text-stroke`; `text-wrap: balance`, `hyphens`, `text-emphasis` yes |
| C25 | Text decoration, `text-shadow` | yes | partial | unassigned | th:css_css-text-decor, ref:css_css-text-decor | — | `css decor no text-underline-position: under`, `no text-decoration-skip-ink: none` |
| C26 | Table properties | yes | partial | unassigned | th:css_css-tables | — | `css table no empty-cells: hide` |
| C27 | Transforms (2D/3D) | yes | partial | unassigned | th:css_css-transforms, th:css_css-transforms-1_dev_basic, ref:css_css-transforms | — | `css transform no perspective: 100px`, `perspective-origin` (accepted, ignored: `style/src/properties.rs` "true 3D is a non-goal"), `transform-box` |
| C28 | UI: `cursor`, `user-select`, `caret-color`, `pointer-events`, `appearance`, `resize` | partial | partial | unassigned | th:css_css-ui, ref:css_css-ui | — | `css ui no cursor: pointer`, `no user-select: none`, `no resize: both`, `no touch-action: none` |
| C29 | Lists (`list-style*`) | yes | partial | unassigned | th:css_css-lists, ref:css_css-lists | — | `css list no list-style-type: lower-roman`, `no list-style-type: "-"`, `no list-style-position: inside` (shorthand form yes) |
| C30 | `box-shadow` | yes | done | — | th:css_css-backgrounds | — | `css effects yes` incl. inset lists (E95) |
| C31 | Filters, blend modes, `isolation`, `backdrop-filter` | partial | partial | E100 | th:css_filter-effects, th:css_compositing, ref:css_filter-effects, ref:css_compositing | — | `css effects no filter: url(#f)`; `filter: blur()/drop-shadow()`, `backdrop-filter`, `isolation` yes |
| C32 | Masking: `clip`, `clip-path`, `mask-*` | partial | partial | E100 | th:css_css-masking, ref:css_css-masking, crash:css_css-masking | — | `css effects no clip: rect(…)`, `no clip-path: url(#c)`, `no mask-composite: intersect`; basic shapes and `mask` shorthand yes |
| C33 | `box-decoration-break` | yes | none | unassigned | ref:css_css-break | — | `css effects no box-decoration-break: clone` |
| C34 | `will-change`, `contain`, `@container` units | partial | partial | E103 (`contain`) | th:css_css-will-change, ref:css_css-will-change, ref:css_css-contain | — | `css contain no will-change: transform`; `contain`, `container-type` yes — beyond C++ |
| C35 | Multi-column | no | done | — | ref:css_css-multicol, crash:css_css-multicol | — | beyond C++: `css multicol yes` for all (`layout/src/multicol.rs`) |
| C36 | CSS animations (`animation-*`, `@keyframes`) | yes | partial | E100 | th:css_css-animations, ref:css_css-animations, crash:css_css-animations | — | `css anim no animation-play-state: paused`; timeline/range/composition no (C++ no too) |
| C37 | CSS transitions | yes | partial | E100 | th:css_css-transitions, ref:css_css-transitions | — | `css transition no -webkit-transition: …`, `no transition-behavior` |
| C38 | Paged media / fragmentation (`break-*`, `orphans`, `@page`) | no | none | unassigned | ref:css_css-break, crash:css_css-page | — | `css break no` for all five probes (no print pipeline, same as C++) |
| C39 | CSS Shapes | no | done | — | ref:css_css-shapes | — | beyond C++: `css shapes yes shape-outside: circle(50%)`, used in `layout/src/block.rs` |
| C40 | Anchor positioning / view transitions | no | partial | unassigned | ref:css_css-anchor-position, ref:css_css-view-transitions | — | beyond C++: `css anchor yes anchor-name`, `position-anchor`, `position-try-fallbacks`; `no view-transition-name` |
| C41 | Scroll-driven animations | no | none | unassigned | ref:scroll-animations, crash:scroll-animations | — | `css anim no animation-timeline: scroll()`, `no animation-range: entry` |
| C42 | CSS Houdini / Typed OM / `@property` | no | none | unassigned | ref:css_css-typed-om, ref:css_css-properties-values-api, ref:css_css-paint-api | — | `global CSS undefined`, `global CSSStyleValue undefined` (rs parses `@property`, A8) |
| C43 | CSS-wide keywords, `all` | yes | done | — | th:css_css-cascade, ref:css_css-cascade | — | `css wide yes` incl. `revert-layer` |
| C44 | Units (length, angle, time, resolution) | yes | partial | unassigned | th:css_css-values, ref:css_css-values | — | `css units no width: 1pt`, `1pc`, `1cm`, `1mm`, `1in`, `1Q`, `1ex`, `1ch`, `1dvh`, `1svh`, `1lh` (`style/src/properties.rs` `as_length`: px/%/em/rem/vw/vh/vmin/vmax/cq* only); `media false (min-resolution: 96dpi)` |
| C45 | Math functions `calc`/`min`/`max`/`clamp` (+ `round`, `mod`, trig) | yes | done | — | th:css_css-values | — | `css math yes` for all |
| C46 | Custom properties `var()` | yes | done | — | th:css_css-variables, th:css_css-variables-1_dev_basic, ref:css_css-variables | — | `style/src/properties.rs` `substitute_vars`; `--*` always supported by `@supports` |
| C47 | `env()` | no | done | — | th:css_css-values | — | beyond C++: `css math yes width: env(safe-area-inset-top, 1px)` (fallback honored) |
| C48 | CSS nesting | yes | done | — | th:css_css-nesting, ref:css_css-nesting | — | `at-rule nesting applied` |
| C49 | SVG presentation properties as CSS (`fill`, `stroke*`, `stop-*`, `marker-*` …) | yes | partial | E100 | ref:css_fill-stroke, ref:svg | — | `css svgprops no` for all 28 probes: paint reads them from attributes / inline `style` only (`paint/src/display.rs` `SvgCtx::inherit`), so stylesheet rules do not reach SVG |
| C50 | Obsolete CSS (§Obsolete CSS): `-webkit-` aliases (flex, transform, transition, `-webkit-background-clip`, `-webkit-text-fill-color`) | yes | partial | unassigned | — | — | `css webkit no` for all 15 flex probes, `css transform no -webkit-transform`, `css transition no -webkit-transition`; `css background yes -webkit-background-clip: text`; `-webkit-line-clamp` yes |
| C51 | Other legacy/modern (`zoom`, `text-size-adjust`, `field-sizing`, `interpolate-size`) | no | none | unassigned | — | — | `css misc no` for all six probes |

## Selectors (§Selectors, §Selector caveats)

| # | Area | C++ | rs | Epic | WPT lists | Pass | Reason / notes |
|---|------|-----|----|------|-----------|------|----------------|
| S1 | Type, universal, class, id, attribute (incl. `i`/`s` flags), combinators | yes | done | — | th:css_selectors, th:css_selectors-3_dev_basic, ref:css_selectors | — | every probe `selector match` |
| S2 | Structural pseudo-classes (`:nth-*`, `:first-*`, `:only-*`, `:empty`, `:root`, `:scope`, `of S`) | yes | done | — | th:css_selectors-4_dev_basic | — | every probe `match` |
| S3 | Logical: `:not()`, `:is()`, `:where()`, `:has()` | partial (no `:has`) | partial | unassigned | th:css_selectors-4_dev_basic | — | `selector throws p:not(.a, .zzz) + p` (`:not` takes one compound, `css/src/selector.rs`); `:has` matches — beyond C++ |
| S4 | Linguistic `:lang()`, `:dir()` | partial | partial | unassigned | th:css_selectors | — | `selector throws p:dir(ltr)` |
| S5 | Location / user action (`:link`, `:any-link`, `:visited`, `:target`, `:hover`, `:active`, `:focus*`) | partial | partial | unassigned | th:css_selectors, ref:focus, crash:focus | — | `:link`/`:any-link` match; `:hover`/`:active`/`:focus`/`:focus-visible`/`:focus-within`/`:target` exist in `PseudoClass` (window shell); no `:visited` variant |
| S6 | Input pseudo-classes | partial | partial | unassigned | th:css_selectors, ref:html_semantics_forms_the-input-element | — | `:enabled`/`:disabled`/`:checked`/`:placeholder-shown`/`:required`/`:valid`/`:out-of-range`/`:read-only` match; `selector nomatch input:in-range` (range input), `nomatch :indeterminate`, `nomatch :user-invalid` |
| S7 | `:defined`, `:host`, `::slotted()` | yes | partial | unassigned | th:css_shadow_basic, th:css_css-shadow, ref:css_css-shadow | — | `::slotted` and `:host` in `css/src/parser.rs`; `selector nomatch :defined` (no variant in `PseudoClass`) |
| S8 | Pseudo-elements `::before`, `::after`, `::first-letter`, `::first-line`, `::marker`, `::placeholder`, `::selection` | partial | partial | E101 (`::selection`); rest unassigned | th:css_css-pseudo, ref:css_css-pseudo, crash:css_css-pseudo | — | `selector throws p::first-line`, `throws ::selection`; `::marker`/`::placeholder` style — beyond C++ |
| S9 | `:modal`, `:popover-open`, `:open`, `:fullscreen` | no | partial | unassigned | th:css_selectors | — | `PopoverOpen` variant exists; `:modal`/`:open`/`:fullscreen` have none |

## @-rules (§@-rules)

| # | Area | C++ | rs | Epic | WPT lists | Pass | Reason / notes |
|---|------|-----|----|------|-----------|------|----------------|
| A1 | `@import` | yes | none | unassigned | th:css_css-cascade, ref:css_css-cascade | — | `at-rule import ignored`; `css/src/lib.rs` test "@import still skipped" — imported sheets are never fetched |
| A2 | `@media`, `@supports` | yes | done | — | th:css_css-conditional, ref:css_css-conditional | — | `at-rule media applied`, `at-rule supports applied` |
| A3 | `@font-face` | yes (no `font-display`) | partial | unassigned | th:css_css-fonts, ref:css_css-fonts | — | TTF/OTF load (E6-M2, `paint/src/lib.rs`); WOFF/WOFF2 skipped ("fontdue can't read") |
| A4 | `@keyframes` | yes | done | — | th:css_css-animations | — | captured in `css/src/parser.rs`, applied in `style/src` |
| A5 | `@namespace` | yes | none | unassigned | ref:css_css-namespaces | — | `at-rule namespace ignored` (no `namespace` in `css/src/parser.rs`) |
| A6 | `@charset` | yes | none | E98 | ref:encoding | — | always UTF-8 (E1) |
| A7 | `@counter-style` | no (stub) | done | — | ref:css_css-counter-styles | — | beyond C++: captured (E42-M3, `css/src/parser.rs`) and used by `style/src/counters.rs` |
| A8 | `@layer`, `@container`, `@scope`, `@property` | no | partial | unassigned | ref:css_css-cascade, ref:css_css-contain, ref:css_css-properties-values-api | — | beyond C++: `at-rule layer applied`, `at-rule scope applied`; `@container` handled in `style/src/container.rs` (probe can't see it); `@property` parsed only |
| A9 | `@page`, `@starting-style`, `@document`, other | no | none | unassigned | crash:css_css-page | — | `at-rule starting ignored`, `at-rule document ignored`; no `"page"` in `css/src/parser.rs` |

## Media queries (§@media query features, §CSS — Media Queries rows)

| # | Area | C++ | rs | Epic | WPT lists | Pass | Reason / notes |
|---|------|-----|----|------|-----------|------|----------------|
| M1 | `width`/`height`/`aspect-ratio`/`orientation`/`resolution` (range syntax too) | yes | partial | unassigned | th:css_mediaqueries, ref:css_mediaqueries | — | `media true (width >= 1px)`, `true (min-resolution: 1dppx)`; `media false (min-resolution: 96dpi)` |
| M2 | `device-width`/`device-height`/`device-aspect-ratio` | yes | none | unassigned | th:css_mediaqueries | — | `media false (min-device-width: 1px)`, `false (min-device-aspect-ratio: 1/100)` |
| M3 | `color`, `color-index`, `monochrome`, `grid`, `scan` | yes | none | unassigned | th:css_mediaqueries | — | `media false (color)`, `false (color-index: 0)`, `false (monochrome: 0)`, `false (grid: 0)` |
| M4 | `hover`/`pointer` and `any-*` | yes (hard-coded) | partial | unassigned | th:css_mediaqueries | — | `media true (hover: hover)`, `true (pointer: fine)`; `false (any-hover: hover)`, `false (any-pointer: fine)` |
| M5 | `update`, `overflow-block/inline`, `scripting`, `display-mode` | yes (hard-coded) | none | unassigned | th:css_mediaqueries | — | `media false (update: fast)`, `false (scripting: enabled)`, `false (display-mode: browser)`, `false (overflow-block: scroll)` |
| M6 | `prefers-*`, `forced-colors`, `dynamic-range`, `color-gamut` | no | partial | unassigned | th:css_mediaqueries | — | beyond C++: `media true (prefers-color-scheme: light)`, `(prefers-reduced-motion: …)`, `(prefers-contrast: …)`; `false (forced-colors: none)`, `false (color-gamut: srgb)` |
| M7 | Media types (`all`, `screen`, `print`, `not`) | yes | done | — | th:css_mediaqueries | — | `media true screen`, `true all`, `true not print` |

## Cross-origin script API access (§Cross-origin script API accessSection)

| # | Area | C++ | rs | Epic | WPT lists | Pass | Reason / notes |
|---|------|-----|----|------|-----------|------|----------------|
| X0 | `Window.focus/blur/postMessage/frames/length/top/location`, `Location.replace/href` across origins | yes | none | E99 | th:html_postmessage | — | no second browsing context (H13); `global postMessage undefined`, `global frames undefined`, `global top undefined` |

## HTTP (§HTTP: CORS, X-Frame-Options, X-Content-Type-Options, CSP)

| # | Area | C++ | rs | Epic | WPT lists | Pass | Reason / notes |
|---|------|-----|----|------|-----------|------|----------------|
| P1 | CORS response headers (`Access-Control-Allow-*`, `-Expose-Headers`) | yes | none | E98 (simple check), E102 | th:cors | — | no `access-control` in `net/src`, `js/src` (code search) |
| P2 | CORS request headers and preflight (`OPTIONS`) | yes | none | E102 | th:cors | — | no preflight in `net/src` |
| P3 | `X-Frame-Options` / `frame-ancestors` | yes | none | E99 | th:x-frame-options, th:frame-ancestors | — | no `x-frame-options` in `crates/`; no nested frames (H13) |
| P4 | `X-Content-Type-Options: nosniff` | yes | none | E102 | th:xhr_basic | — | no `nosniff` in `crates/` |
| P5 | CSP directives (`default-src`, `script-src`, `style-src`, `img-src` …) and sources (`'self'`, nonce, hash …) | yes | none | E102 | th:csp, ref:content-security-policy | — | `csp inline-script ran` and `csp inline-style applied` under `script-src 'none'; style-src 'none'` |
| P6 | Cookies | yes | partial | E102 | th:cookies | — | cookie jar in `net/src` (`http.rs`, `cache.rs`); `member d.cookie string`; `SameSite`/`HttpOnly` gating is E102 scope |
| P7 | Mixed content, referrer policy, secure contexts | yes | partial | unassigned | th:mixed-content, th:referrer-policy | — | `member window.isSecureContext boolean`; no referrer-policy handling in `net/src` |

## SVG (§SVG)

| # | Area | C++ | rs | Epic | WPT lists | Pass | Reason / notes |
|---|------|-----|----|------|-----------|------|----------------|
| G1 | Structure: `svg`, `g`, `defs`, `use`, `symbol`, `image`, `a` | yes | done | — | ref:svg, crash:svg | — | `paint/src/display.rs` `walk_svg` arms; SVG as `<img>`/background too (E90) |
| G2 | `switch` | yes | none | unassigned | ref:svg | — | no `switch` arm in `paint/src/display.rs` `walk_svg`; children not drawn |
| G3 | Shapes `rect`, `circle`, `ellipse`, `line`, `polyline`, `polygon`, `path` | yes | done | — | ref:svg | — | `build_shape` in `paint/src/display.rs` |
| G4 | Text `text`, `tspan` (+ `textPath`) | yes | done | — | ref:svg | — | `emit_svg_text`; `textPath` beyond C++ |
| G5 | Paint servers `linearGradient`, `radialGradient`, `stop`, `pattern` | partial (no `pattern`) | done | — | ref:svg | — | `pattern` beyond C++ (E38-M2) |
| G6 | `clipPath`, `mask`, `marker` | yes | done | — | ref:css_css-masking, ref:svg | — | E38-M3, E55-M2/M3 |
| G7 | `script`, `style` inside SVG | yes | partial | E100 | th:svg_interact | — | `<style>` rules do not reach SVG paint (C49) |
| G8 | Filter primitives (`feGaussianBlur` + 9 others) | yes | partial | E100 | th:css_filter-effects, ref:css_filter-effects | — | only `feGaussianBlur` (`paint/src/display.rs` `svg_filter_blur`: "other primitives are non-goals") |
| G9 | SMIL `animate`, `animateTransform`, `animateMotion`, `mpath`, `set` | yes | none | E100 | ref:svg, th:svg_interact | — | no `animate` handling in `crates/` (code search); `member anim.beginElement undefined` |
| G10 | `foreignObject` | partial | none | unassigned | ref:svg | — | no `foreignObject` arm in `walk_svg` |
| G11 | SVG DOM (`SVG*Element`, `getBBox`, `getTotalLength`, `createSVG*`, animated values) | partial | none | unassigned | th:svg_types, th:svg_interact | — | `member r.getBBox undefined`, `path.getTotalLength undefined`, `svg.viewBox undefined`, `r.namespaceURI undefined`; `member d.createElementNS undefined` |

## Additional Supported APIs (§Additional Supported APIs and its subsections)

| # | Area | C++ | rs | Epic | WPT lists | Pass | Reason / notes |
|---|------|-----|----|------|-----------|------|----------------|
| X1 | XMLHttpRequest | yes | partial | E98 | th:xhr_basic, th:xhr_single_thread | — | synchronous inside `send()` (`js/src/dom/xhr.rs`); `member newXMLHttpRequest().responseType undefined`, `…upload undefined`, `…timeout undefined`, `global ProgressEvent undefined` |
| X2 | EventSource | yes | none | E102 | — | — | `global EventSource undefined` |
| X3 | Blob, File, FileReader, FormData | yes | partial | E98 | th:fileAPI, ref:FileAPI, crash:FileAPI | — | `global FormData function`; `global Blob undefined`, `global File undefined`, `global FileReader undefined`, `global URL.createObjectURL undefined` |
| X4 | Geolocation | yes | none | unassigned | th:geolocation | — | `global navigator.geolocation undefined` |
| X5 | AbortController & AbortSignal | yes | partial | E98 | th:dom_abort | — | constructors are functions; `member AbortSignal.abort undefined`, `AbortSignal.timeout undefined`, `newAbortController().signal.throwIfAborted undefined` |
| X6 | Fetch API (`fetch`, `Headers`, `Request`, `Response`, Body) | yes | partial | E98 | th:fetch_basic, ref:fetch, crash:fetch | — | `global fetch function` (resolved at once, `js/src/dom/fetch.rs`); `global Headers undefined`, `global Request undefined`, `global Response undefined` |
| X7 | URL & URLSearchParams | partial | partial | unassigned | th:url | — | `global URL function`, `.searchParams`/`.origin` work; `global URL.canParse undefined`, `member newURLSearchParams('a=1').sort undefined`, `.size undefined` |
| X8 | Encoding: TextEncoder / TextDecoder | yes | none | E98 | ref:encoding, crash:encoding | — | `global TextEncoder undefined`, `global TextDecoder undefined` |
| X9 | Streams (`ReadableStream`, readers, strategies) | partial | none | unassigned | th:streams, crash:streams | — | `global ReadableStream undefined`, `global CountQueuingStrategy undefined` |
| X10 | CSP API surface (`SecurityPolicyViolationEvent`, enforcement) | yes | none | E102 | th:csp | — | see P5; `global SecurityPolicyViolationEvent undefined` |
| X11 | WebGL 1/2 | flag | none | — | crash:webgl | — | non-goal; see B4 |
| X12 | Performance | yes | partial | unassigned | — | — | see D26 |
| X13 | Crypto (`getRandomValues`, `randomUUID`; `subtle` flagged) | yes | partial | E106 | th:webcrypto | — | see D27 / B15 |
| X14 | Forms runtime, Selection/editing, Range edge cases, Canvas 2D details | yes | partial | E101, E100 | th:html_textfieldselection, th:selection, crash:editing, th:2dcontext | — | see H9, D6, D7, D8, D23 |
| X15 | Inspector / Debugger / Profiler / memory APIs, console | partial | partial | E105 (CDP) | — | — | `console.log`/`error`/`assert`/`table` present; `member console.time undefined`, `member console.trace undefined`; no CDP |
| X16 | Pointer / keyboard / touch / drag events, animation / transition events | yes | partial | E101, E100 | th:touch_events, th:uievents_wheel, crash:pointerevents | — | see V3, V4, V8; `global DragEvent undefined` |
| X17 | ECMAScript engine (Escargot vs Boa) | yes | partial | unassigned | — | — | Boa: `member FinalizationRegistry throws`; modern builtins present (`Promise.withResolvers function`, `Array.prototype.findLast function`) |
| X18 | JavaScript Intl & locale | yes | none | E106 | — | — | `global Intl undefined` (B16) |
| X19 | Media additional details (`HTMLMediaElement` runtime) | yes | none | — | th:html_media_muted | — | non-goal (playback); see D19 |
| X20 | Clipboard (`navigator.clipboard`, `ClipboardEvent`) | partial | none | E101 | — | — | `global navigator.clipboard undefined`, `global ClipboardEvent undefined` |
| X21 | `requestIdleCallback`, `atob`/`btoa`, `reportError`, `structuredClone` | yes | partial | E98 (`atob`/`btoa`); rest unassigned | th:html_basic | — | `global atob undefined`, `global btoa undefined`, `global requestIdleCallback undefined`; `global structuredClone function` |

## Web Device API (§Web Device API)

| # | Area | C++ | rs | Epic | WPT lists | Pass | Reason / notes |
|---|------|-----|----|------|-----------|------|----------------|
| W1 | `window.tizen` (Application, MessagePort …) | flag (Tizen) | none | — | — | — | non-goal (Tizen port); `global tizen undefined` |

## Accessible Rich Internet Applications (§WAI-ARIA)

| # | Area | C++ | rs | Epic | WPT lists | Pass | Reason / notes |
|---|------|-----|----|------|-----------|------|----------------|
| R1 | `aria-label`, `aria-labelledby`, `aria-describedby`, `aria-hidden` (attribute level, feeds TTS name) | yes | partial | unassigned | — | — | attributes round-trip as plain attributes; no TTS consumer; `member p.role undefined`, `member p.ariaLabel undefined` (same as C++) |

## Web Speech APIs (§Web Speech APIs)

| # | Area | C++ | rs | Epic | WPT lists | Pass | Reason / notes |
|---|------|-----|----|------|-----------|------|----------------|
| T1 | `SpeechSynthesis*` | yes (x86_64) | none | unassigned | — | — | `global speechSynthesis undefined`, `global SpeechSynthesisUtterance undefined` |

## WebRTC (§WebRTC)

| # | Area | C++ | rs | Epic | WPT lists | Pass | Reason / notes |
|---|------|-----|----|------|-----------|------|----------------|
| RT1 | `RTCPeerConnection` etc., `getUserMedia` | flag | none | — | th:webrtc, th:mediacapture-streams, th:mediacapture-fromelement | — | non-goal; `global RTCPeerConnection undefined`, `global navigator.mediaDevices undefined` |

## WebAudio (§WebAudio)

| # | Area | C++ | rs | Epic | WPT lists | Pass | Reason / notes |
|---|------|-----|----|------|-----------|------|----------------|
| WA1 | `AudioContext`, nodes, `decodeAudioData`, AudioWorklet | yes (x86_64) | none | — | th:webaudio_* (31 lists), crash:webaudio_* | — | non-goal; `global AudioContext undefined`, `global OfflineAudioContext undefined` |

## WebSocket (§WebSocket, §Final cleanup)

| # | Area | C++ | rs | Epic | WPT lists | Pass | Reason / notes |
|---|------|-----|----|------|-----------|------|----------------|
| WS1 | `WebSocket` | yes | none | E102 | th:websocket | — | `global WebSocket undefined` |
| WS2 | Final-cleanup gaps (`BroadcastChannel`, `URLPattern`, `Compression/DecompressionStream`, File System Access, `navigator.storage`, `Notification`, `caches`) | no | none | — (C++ none too) | crash:web-locks, th:permissions | — | all `global … undefined`: `BroadcastChannel`, `URLPattern`, `CompressionStream`, `showOpenFilePicker`, `navigator.storage`, `Notification`, `caches` |
| WS3 | Final-cleanup member gaps (`Event.composedPath`, `composed`, `HTMLFormElement.requestSubmit`, `Node.getRootNode`) | partial | none | unassigned | th:dom_basic | — | `member newEvent('x').composedPath undefined`, `member newEvent('x').composed undefined`, `tag form.requestSubmit undefined`, `member p.getRootNode undefined` |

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
