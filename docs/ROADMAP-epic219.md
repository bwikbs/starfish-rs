# Roadmap — Epic 219: `text-box-trim`

The space over the first and under the last line of a block, which comes from the line height and the font, can be taken off, so that the text begins and ends where the box does (CSS Inline 3 §5).

| Milestone | What | Where | ✅ |
|---|---|---|---|
| **E219-M1** | `text-box` is the shorthand of `text-box-trim` and `text-box-edge`; the second is inherited. | `style/src/text_box.rs` | ✅ |
| **E219-M2** | The first and the last line in the flow of a block are as much lower as is trimmed: to the text, the capitals, the x-height or the baseline of the block that has the line. A box between, with a border or padding on that side, stops it. Vertical lines, the line before a clamp point, and floats beside or after these lines too. | `trim_children` in `layout/src/block.rs`; `line_of` in `layout_inline`, `layout/src/inline.rs` | ✅ |
| **E219-M3** | An inline box with `text-box-trim` has its background and border end at the `text-box-edge`. | `nest_inline_decos`, `layout/src/inline.rs` | ✅ |
| **E219-M4** | A multi-column box trims the first and the last line of each column, and more lines fit for it; with spanners, its very start and end. | `Long::parts`, `layout/src/multicol.rs` | ✅ |

WPT: 29,718 of 31,320 → 29,802 of 31,404. 84 tests are switched on and none is lost.

## Not done

- `box-decoration-break: clone`, with which a box in columns is trimmed in each (`text-box-trim-multicol-003`).
- The sides of ideographs: `ideographic` and `ideographic-ink` are as `text`.
- A float before the first text is at the top of the box, not where the line would begin without the trim (`out-of-flow-002`).
- Annotations of a ruby on a trimmed line still make that higher on the other side (`text-box-trim-ruby-*`), and so does an initial letter (`text-box-trim-initial-letter-*`).
- `text-fit` (`css-text/text-fit/text-box.html`).
- Two files ask for what is not there and cannot pass: `text-box-trim-om-001` sets `text-box-trim: both`, no value of it, and `text-box-on-non-root-inline-box` loads a style sheet that does not exist.
