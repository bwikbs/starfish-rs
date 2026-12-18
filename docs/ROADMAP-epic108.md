# Roadmap — Epic 108: the API pages expect

Tracking issue #2. Runs after Epic 105 and before Epic 106: what E105's
Puppeteer, Playwright and testdriver runs found missing is used by ordinary
pages; IndexedDB and `Intl` are used by fewer.

## Where it stands (probed after E105)

`docs/examples` render well and WPT stands at 58 %, but a page that asks
for one of these gets `undefined` or throws:

- **`getComputedStyle`** answers for about 30 properties; `border-*`,
  `outline-*`, `transform`, `transition-*`, `font-family`, `line-height`, … are
  missing, so are `length` and the `::before` argument.
- **Style sheets added by scripts** are painted but scripts do not see them:
  `style.sheet` is undefined, `getComputedStyle` and all geometry use the
  sheets collected before the first script (`DomState::author_sheets`).
- **Element interfaces**: `new Image()`, `img.naturalWidth` / `complete`,
  `form.submit()` / `reset()`, `input.min` / `required` / `form`,
  `table.rows` / `insertRow`, `dialog.showModal()`, `details.open`,
  `label.control`, `link.rel`, `script.async`, `a.rel`, …
- **Window and document**: `window.onerror`, `onload`, … (nothing reads them),
  `unhandledrejection`, `alert` / `confirm` / `prompt`, `open`, `close`, `stop`,
  `document.forms` / `images` / `links` / `scripts`, `performance.mark` /
  `measure` / `timing`, `PerformanceObserver`, `requestIdleCallback`,
  `reportError`, `console.time` / `group` / `count`, `navigator.onLine` / `vendor` / ….
- **Geometry**: images have no intrinsic size in the scripts' layout,
  `getBoundingClientRect` ignores transforms, `scrollHeight` sees direct
  children only, the page's height ignores positioned content, `ch` is half an
  em, `clientTop` is 0.

Running a large Preact application (two nested frames, webpack chunks, 2,600
CSS declarations) against Chrome added these; what was found on the way is
fixed (frame URLs, sizes and sheets, late `script.src`, `DOMTokenList`,
attribute case, `border-box` flex / grid heights, grid track sizing,
`word-break: break-word`, `::-webkit-scrollbar`, a Boa parser bug). Open, in
the order the application needs them:

1. ✅ **`load` / `error` events** of `<link>` and `<img>`, `new Image()`,
   `img.complete` / `naturalWidth` (M1): webpack waits for them.
2. ✅ **Frames that change are styled from nothing**: each animation frame in an
   `<iframe>` builds the rule index again (`CascadeCache::new`, 73 % of the idle
   CPU) — keep it with the sheets (M3).
3. ✅ (`docs/design/E108-M4.md`) **Layout from scratch** for each `scrollHeight` / `offsetWidth` read and each
   change: 93 % of the time of a 2,700-node list, and nested grid / flex boxes
   are measured again at every level (M4).
4. ✅ **Canvas background**: the root / body background does not cover the canvas,
   and positioned content below the body's end is cut off (M4).
5. ✅ `width` / `height: fit-content | min-content | max-content` (parsed, not used),
   `grid-auto-columns` (M4).
6. ✅ SVG: `gradientTransform` on gradients, lowercase SVG tag names in HTML
   (`<lineargradient>`) (M4).
7. ✅ A kept-alive connection the server closed is an error instead of a new
   request (M2).

8. ✅ Setting up a window (a page or an `<iframe>`) takes 75 ms: every shim is
   parsed and compiled again for each realm (M3 or later). Now 55 ms: parsing
   copied parenthesised expressions once per nesting level. What is left is
   parsing 250 KB; installing big shims on first use is the next step.

Comparing the place of every element of small everyday pages with Chrome
found more; fixed at once: `currentColor` (only `border-color` knew it), floats
after the first full row took one row each, gradient stops written
`rgb(1, 2, 3)`, `::before` / `::after` that are not inline, scaled content drawn
blurred or cut at the page's edge, `el.querySelector()` finding `el` itself,
`:scope`. Then (M7) margins that collapse, `line-height: normal` from the font,
borders on whole pixels, the table, grid and flex algorithms, the painting order.

## Milestones

| Milestone | Scope | Files | Done-when | Status |
|-----------|-------|-------|-----------|--------|
| **E108-M1** | Element interfaces: reflected attributes and the members of forms, controls, tables, images, links, scripts, `<dialog>`, `<details>`, labels; `Image` / `Option` / `Audio`. | `js/src/dom/html.{rs,js}` (new) | the probe's element lists are empty; WPT `html_*` up | ✅ |
| **E108-M2** | Window and document: event handler attributes on `window`, `ErrorEvent`, `unhandledrejection`, dialogs, collections, `performance`, idle callbacks, `console`, `navigator`. | `js/src/dom/window.{rs,js}` (new), `js/src/console.rs` | the probe's window list holds only non-goals | ✅ (`docs/design/E108-M2.md`) |
| **E108-M3** | Styles as scripts see them: live author sheets, `style.sheet`, `CSSStyleSheet`; every property in `getComputedStyle`, pseudo-elements. | `js/src/dom/{computed,sheets}.{rs,js}`, `style/src/{serialize,shorthands}.rs` (new) | a property the engine computes is answered | ✅ (`docs/design/E108-M3.md`) |
| **E108-M4** | Geometry as painted: image sizes, transforms, recursive scroll extent, page height, root background, `ch` from the font. | `layout/src/`, `paint/src/lib.rs`, `js/src/dom/geometry.rs` | reftests and `css_cssom-view` up | ✅ |
| **E108-M5** | Input leftovers: `wheel` events, modal dialogs (top layer, position, focus, backdrop, inert: WPT `modal-dialog-in-table-column`, `inert-node-is-not-highlighted`), form state apart from the attributes (`reset()`, dirty values, `<option>` selectedness, `:indeterminate`), what `click()` activates, `focus()` at once, `Range` geometry, `document.evaluate`, `:dir()`. | `engine/src/shell.rs`, `js/src/dom/` | testdriver lists up | ✅ (`docs/design/E108-M5.md`; form state, `Range` geometry, `document.evaluate` and a real top layer moved to the backlog) |
| **E108-M7** | Everyday layout as in Chrome: margin collapsing, `line-height: normal`, whole-pixel boxes, then whatever else a comparison of element rectangles shows. Before M2. | `layout/src/` | the comparison pages have the same rectangles | ✅ (`docs/design/E108-M7.md`) |
| **E108-M8** | Scrolling as in Chrome: `position: fixed` stays in the window, `position: sticky`, `overflow-x` and `overflow-y` apart. After M7. | `paint/src/{lib,order,display}.rs`, `engine/src/shell.rs`, `js/src/dom/geometry.rs` | a fixed header stays, a sticky one sticks, in the window and in a scroller; WPT `css_css-position` up | ✅ (`docs/design/E108-M8.md`) |
| **E108-M9** | Backgrounds as in Chrome: sizes, positions and origins of gradients and of SVG files without a size, rounded clips. Then what is drawn the same way: borders and border images, outlines, masks, `clip` and basic shapes, text decorations, the borders of `<table border>` and `<hr>`, photos turned by their EXIF data. | `style/src/{properties,gradient,hints}.rs`, `paint/src/{background,gradient,border,border_image,decoration,svg_viewport}.rs` | the comparison pages look the same; WPT `css_css-backgrounds`, `css_css-masking` up | ✅ (`docs/design/E108-M9.md`) |
| **E108-M6** | Integration: full WPT run, baselines, PARITY, HANDOFF. | docs | no regression | ✅ (`docs/design/E108-M6.md`; 74.1 % of all tests, after 59.0 %; what passed before and fails now is in `docs/WPT.md`) |

## Non-goals

Media playback, `OffscreenCanvas`, streams, custom element internals, Houdini
(`attributeStyleMap`), service workers, view transitions.

Common done-when (every milestone): as Epic 105.
