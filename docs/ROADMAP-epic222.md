# Roadmap — Epic 222: custom highlights

`CSS.highlights` and `::highlight(name)` (CSS Custom Highlight API 1): a page colors ranges of its text — what a search found, a selection, code — without an element around each.

| Milestone | What | Where | ✅ |
|---|---|---|---|
| **E222-M1** | `Highlight`, `HighlightRegistry`, `CSS.highlights` and `highlightsFromPoint()`. The points of a `Range` are in the document, so that the painter sees one that moved. | `js/src/dom/highlight.{js,rs}`; `Document::{range, set_highlights, highlighted_ranges}` | ✅ |
| **E222-M2** | The styles of `::highlight(name)` and `::selection`: by all rules of the cascade, inherited from the parent's highlight, `em` and `var()` from the element, only the properties that apply; also in `getComputedStyle()`. They are worked out for the text that has one, when it is painted. | `style/src/highlight.rs` (was `selection.rs`) | ✅ |
| **E222-M3** | Painting: by priority and order; backgrounds, shadows, the text in the color of the highest that has one, lines, and the text's own lines in that color. The space between two words belongs to the range it is in. | `paint/src/selection.rs` | ✅ |

WPT: 30,090 of 31,691 → 30,207 of 31,802 (95 tests switched on, 16 more listed).

These passed by accident and fail now: `custom-highlight-painting-below-grammar` (there are no grammar errors here; nothing was highlighted in the test and its reference), `custom-highlight-painting-iframe-006` (a range that moves to the document of a frame), and `caret-shape-block-001` and `-rtl` of css-ui (the reference has its block by a highlight, and `caret-shape` is not done here).

## Not done

- Ranges do not follow changes of the document (`custom-highlight-painting-010`, `-011`, `-invalidation-006`), nor can they be in the document of a frame (`-iframe-002` to `-006`).
- Vertical text, the `::first-letter`, images, and shadow trees have no highlights.
- `::target-text`, `::spelling-error`, `::grammar-error` and `::search-text`.
- The background of an inline element with only a space in it is not painted; the references of `highlight-text`, `highlight-text-replace` and `highlight-painting-currentcolor-*` have such.
- `::part(name)::highlight(name)`.
