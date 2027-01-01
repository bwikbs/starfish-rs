# Roadmap — Epic 226: real scroll snapping

`scroll-snap-type` was a matter of painting: the direct children of a scroll container moved what was painted, while scripts read another offset; the window did not snap, nor did anything a script scrolled. Now every scroll ends where CSS Scroll Snap 1 wants it, whoever scrolled.

| Milestone | What | Where | ✅ |
|---|---|---|---|
| **E226-M1** | Where a scroll container comes to rest: snap areas at any depth (also transformed ones, pseudo-elements, and those whose containing block is the scroll container), the snapport with `scroll-padding`, `scroll-margin`, `mandatory` and `proximity`, the two axes together (what one snaps to must be seen on the other), areas larger than the snapport, `scroll-snap-stop: always`, writing modes, the window with the writing mode of `<body>`. All scrolls of scripts go through it. The grammar of the `scroll-snap-*`, `scroll-margin-*` and `scroll-padding-*` properties with the logical ones. | `layout/src/snap.rs` (`Snapper`); `view.js`; `style/src/{text_lines,grammar,shorthands,properties}.rs` | ✅ |
| **E226-M2** | After a new layout it stays with what it was snapped to: of several that with the focus, that of the fragment, the innermost, the one for both axes, the first. | `Snapper::stay`; `Document::snapped`; `shown.rs` (`snap_again`) | ✅ |
| **E226-M3** | The user: once a finger, the wheel or the fling is done, it glides to where it snaps; a finger that rests holds the page. Keys go onward and not back. In frames too, which now also fire `scroll` and `scrollend` for their scroll containers. | `view.js` (`settle`); `Page::{scroll_ended, hold_page}`; `touch.rs` | ✅ |
| **E226-M4** | `SnapEvent`, `scrollsnapchange` and `scrollsnapchanging`. `focus()` scrolls what is out of view to the middle of each scroll container around it, unless `preventScroll` is set. | `view.js` (`tellSnapped`, `focused`) | ✅ |
| **E226-M5** | `@container scroll-state(snapped)`: left out of Epic 225. | `css/src/container.rs`; `layout/src/containers.rs` | ✅ |
| **E226-M6** | The arrow keys, Page Up/Down, Space, Home and End scroll the scroll container with the focus in it, and the window when that is at its end. | `engine/src/shell.rs` | ✅ |

An absolutely positioned box in a scroll container that is not its containing block now counts for what scrolls it: the page reaches as far as that.

WPT: 30,447 of 32,041 → 30,576 of 32,168. 127 tests were switched on (117 of `css-scroll-snap`, 10 of `scroll-state(snapped)`), of which 113 pass; 16 that were on before pass now.

## Not done

- `scroll-initial-target` (CSS Scroll Snap 2, tentative; 18 tests).
- The fragment in the URL of an `<iframe>` has no target there: `:target` matches nothing and nothing scrolls. Four files of these tests need it, for the target to stay with.
- A snap area cut into columns (`multicol-001`) has one box here.
- `capturing-snap-positions` wants an element with a `scroll-snap-type` that does not scroll to keep the areas in it from its scroll container; `snap-area-capturing-*` want the opposite, as browsers do and the specification says now.
- The window of a page with `overflow: hidden` on the root does not reach past the root box for scripts either (`changing-scroll-snap-type-on-root-element`).
- A style of a `::before` or `::after` without `content` is not kept, so `getComputedStyle` gives that of the element (`scroll-state-snapped-pseudo`).
- Going to a fragment from a script scrolls the window only, not the scroll containers around the target (`smooth-anchor-scroll-in-snap-container`).
- Scroll containers cannot be dragged by their scrollbars, and one without a `tabindex` does not take the focus.
