# Roadmap — Epic 218: `line-clamp`

Content that ends after a number of lines or where the height of a box does (CSS Overflow 4 §4), in place of an ellipsis drawn over a finished layout. Most of its tests say how high a box is in `lh`, which no CSS length knew, so that unit is here too.

| Milestone | What | Where | ✅ |
|---|---|---|---|
| **E218-M1** | `line-clamp` is the shorthand of `max-lines`, `block-ellipsis` and `continue`, and `-webkit-line-clamp` a second one. A `-webkit-box` that clamps has the computed `display` it is laid out with. | `style/src/clamp.rs` | ✅ |
| **E218-M2** | The clamp point is found in a layout of all the content, which is then laid out again without what comes after it, so that margins, borders and padding around the last line are right. With `auto` the height decides. What is cut off is not seen, nor scrolled to; a float that goes past the end is cut there. | `layout/src/clamp.rs` | ✅ |
| **E218-M3** | The last line makes room for the ellipsis, or any other text, where it could have been broken, and is aligned and balanced with it. | `cut` in `layout_inline`, `layout/src/inline.rs` | ✅ |
| **E218-M4** | The units `lh` and `cap`, and those of the root element's font: `rlh`, `rcap`, `rch`, `rex` and `ric`. In `line-height` and the font size `lh` is that of the parent. `ic` is the advance the font has for it. | `FontUnits`, `RootUnits` in `style/src/lib.rs`; `with_line` in `style/src/cascade.rs` | ✅ |

WPT: 29,549 of 31,153 → 29,718 of 31,320. 167 tests are switched on and three that failed pass. One is lost: `webkit-line-clamp-035` wants the word that does not fit cut in its middle, where `webkit-line-clamp-036` and `text-wrap-balance-line-clamp-004`, which pass now, want it gone as a whole, as the specification does.

## Not done

- `text-box-trim`, which also trims the line a box is clamped after (`text-box-trim-line-clamp-*`).
- `continue: discard` in a multi-column box (`discard-multicol-*`); in another it is as `collapse`.
- `text-overflow: <string>` (`line-clamp-with-text-overflow-string-003`).
- `::first-line` of a box around a block with a colour of its own (`block-ellipsis-008`).
- Annotations of a ruby on the last line that take the padding below it (`line-clamp-auto-with-ruby-005`), and the line heights of quirks mode there (`block-ellipsis-quirk-001`).
- `lh` in registered custom properties, in style queries, and while a transition of `line-height` runs.
- More than four clamped boxes in each other: the fifth does not clamp.
