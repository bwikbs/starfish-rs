# Roadmap — Epic 207: CSSOM View, scrolling and where things are

A box whose content starts at the right or the bottom could not be scrolled to the rest of it. `behavior: 'smooth'` jumped,
`scrollIntoView` knew neither margins nor frames, and empty inline elements and `<br>` were at 0, 0.

| Milestone | What | Where | ✅ |
|---|---|---|---|
| **E207-M1** | Scroll offsets from 0 to the left (rtl, `vertical-rl`, `row-reverse`) and up (`column-reverse`, rtl in vertical lines), for scripts, the wheel, snapping, sticky boxes and the scrollbar. Blocks in vertical rtl start at the bottom. | `scroll_range`, `scroll_extent` in `layout/src/lib.rs` | ✅ |
| **E207-M2** | Smooth scrolling in steps, by `behavior` or `scroll-behavior`; a scroll by the user or another one interrupts it, the same one again does not. The scroll methods return promises of `{ interrupted }`. | `glide`, `scrollTo` in `view.js` | ✅ |
| **E207-M3** | `scrollIntoView` goes through the containing blocks, not the parents; `scroll-margin`, `scroll-padding`, writing modes, `container`, SVG shapes, and out of frames of the same origin. `scrollParent()`. | `reveal` in `view.js`, `scrollers`, `scroll_area` in `geometry.rs` | ✅ |
| **E207-M4** | The place of empty inline elements and `<br>`; `offsetParent` of fixed boxes and `<body>`; `scrollingElement` and the sizes in quirks mode; client sizes of tables; rounded corners and shadow trees in `elementsFromPoint`; `pageX` and `pageY` as the page is scrolled; media query lists of frames, in the order they were made; `overflow: clip` on one axis and scrolling on the other, with `@supports named-feature(single-axis-scroll-container)`; margins and padding at the end of what is scrolled. | `nothing` in `rects.rs`, `within_corners` in `display.rs`, `frames.rs` | ✅ |
| **E207-M5** | The columns of a table go from the right to the left in rtl. | `place_cells` in `table.rs` | ✅ |

WPT: 25,851 of 27,552 → 25,933 of 27,639. 79 testharness tests and 8 reftests that were switched off are on again.

Tests that passed before by accident and are recorded as failing:

- `css-text/text-group-align/text-group-align-*-vlr` (5): `text-group-align` does nothing here. Test and reference were alike as long as blocks in vertical rtl started at the top as well.
- `css-anchor-position/anchor-scroll-vrl`: the scroller did not scroll to the left, so the anchored boxes had nothing to follow. Boxes do not follow an anchor in a scroller yet; most other `anchor-scroll-*` tests are off.
- `cssom-view/scroll-behavior-smooth-positions` (7 of its subtests): 23 smooth scrolls take longer than the 10 s of page time that the runner gives.
- `cssom-view/visual-scrollIntoView-002`: `scrollIntoView` moved the window for a fixed target. It must move the visual viewport of a zoomed page, which scripts cannot do yet.

## Not done

- The page itself does not scroll to the left in rtl documents.
- `scrollIntoView` in vertical writing modes with floats (floats are not laid out there), `sideways-*`.
- A link to a fragment jumps, also with `scroll-behavior: smooth`. `prefers-reduced-motion` does not stop smooth scrolling.
- The promise of a smooth scroll in a frame that is removed meanwhile stays pending.
- `scrollIntoView` in a frame of another origin stays in that frame.
- `getBoxQuads`, `currentCSSZoom`, `scrollbar-gutter`, `::scroll-marker`, `::scroll-button`.
- A horizontal scrollbar is not drawn; the vertical one is at the right in rtl as well.
- The end margin of a box whose margin collapses with that of its children counts whole in the scrollable overflow.
- Vertical tables in rtl; the table grid in `elementsFromPoint` with collapsed borders.
