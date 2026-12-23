# Roadmap — Epic 156: where the pointer is

Runs after Epic 155. Twelve small apps, each on a library many pages have (Chart.js, D3, CodeMirror,
ProseMirror, Quill, Tiptap, flatpickr, react-select, dnd-kit, SortableJS, React Router, Vue), took the
same steps in Chrome and here, and what differed is what this epic is about.

## Milestones

| Milestone | What | Where | ✅ |
|---|---|---|---|
| **E156-M1** | `offsetX` / `offsetY` are in the target, through its transforms; of a shape, in its `<svg>`. | `js/src/dom/{geometry.rs,view.js}` | ✅ |
| **E156-M2** | `elementFromPoint()` has the paint order (`z-index`), `pointer-events` and `inert`. The gap between the parts of an inline element is the element, for the pointer too. | `js/src/dom/geometry.rs`, `layout/src/rects.rs`, `paint/src/lib.rs` | ✅ |
| **E156-M3** | The shapes and text of an SVG are found where they are painted, with all of `pointer-events`, and have `getBoundingClientRect()`, `getBBox()` of text and `getComputedTextLength()`. | `paint/src/{svg_hit,display}.rs`, `js/src/dom/svg_dom.js` | ✅ |
| | A click is on what the press and the release are both in: an icon has many shapes. | `engine/src/shell.rs` | ✅ |
| **E156-M4** | A press on a button, picture or `user-select: none` leaves the selection as it is; a `<summary>` takes the focus. | `engine/src/select.rs`, `paint/src/lib.rs` | ✅ |
| **E156-M5** | Preserved spaces and tabs have rectangles and carets, also with nothing else on their line. | `layout/src/fragments.rs` | ✅ |
| **E156-M6** | A specified value is written as CSSOM says: `0.5`, `0px`, `", "`, `steps(4)`. `will-change` refuses `all` and the like. | `css/src/tidy.rs`, `style/src/grammar.rs` | ✅ |

## How it works

- **Shapes.** The painter goes over an SVG as it does to paint, but collects `Area`s (path, transform,
  fill rule, stroke, clips) in place of painting. A point is tested against them with a mask of one
  pixel, so a hit is what the rasterizer would fill. The hit list of a page has one box for each
  `<svg>`; which shape it is, is asked only when the pointer is in it.
- **Order.** `elementFromPoint()` finds the boxes at a point first. Only when they are not one in the
  other does it ask in which order the page is painted, which goes over all boxes.
- **Spaces.** Layout keeps no box for preserved spaces, only the room for them. `TextCursor` finds them
  in the source before each fragment, and they take the room before it, or after the line that broke there.

## Numbers

Eight of the twelve apps are the same in every step; the others differ in random ids, in the text of
an error, in what one undo takes back (it goes by time), and as below. The WPT lists that
have to do with this lost nothing and won 13 tests and 26 subtests (`docs/WPT.md`). `elementFromPoint()` on a page of 5,000 rows
takes as long as before; in an SVG of 5,000 circles 5 ms.

## Not done

- Tab on the last control of a page goes to the first one; Chrome leaves the page.
- "Select all" in an editing host is from the host to the host, not from text to text.
- A line with nothing but its newline has no rectangle, and a wrapped line has one caret where
  Chrome has two.
- `getSubStringLength()`, `getStartPositionOfChar()` and the like.
