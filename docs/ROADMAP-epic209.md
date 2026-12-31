# Roadmap — Epic 209: tables and positioning

| Milestone | What | Where | ✅ |
|---|---|---|---|
| **E209-M1** | Columns. One that no cell starts in does not count, unless the layout is fixed or a `<col>` with a cell or a width has it. `<col>` and `<colgroup>` have boxes: their backgrounds are painted, `getBoundingClientRect()` tells where they are. | `place_cells`, `ColumnBox` in `layout/src/table.rs`; `Rects::walk` in `rects.rs` | ✅ |
| **E209-M2** | `visibility: collapse` of rows, row groups, columns and column groups. A cell that goes over one is cut. | `removed`, `offsets`, `LayoutBox::cut` | ✅ |
| **E209-M3** | Heights: percentages of rows and row groups, row groups with a height, `rowspan` over rows of other heights, tables without columns, the baseline of a table, cells whose content scrolls or is a part of the cell high. | `grow_sections`, `grow_rows`, `cell_height`; `line_baseline` in `inline.rs` | ✅ |
| **E209-M4** | Widths: a width on a cell holds for its column, `min-width` and `max-width`, `min-content` and `max-content`, percentages of the padding of cells. | `columns`, `distribute`, `fixed_widths` | ✅ |
| **E209-M5** | Rows and row groups paint their background in their cells. `position: relative` moves rows, row groups and cells. | `emit_in_cells` in `paint/src/display.rs`, `move_parts` | ✅ |
| **E209-M6** | Borders. Which one wins in the collapsed model at equal widths and where lines meet. The initial width is `medium`, a negative one is ignored, `currentcolor` is inherited as that. | `rank`, `medium_borders`, `negative_line` | ✅ |
| **E209-M8** | `<br clear>` and `clear` on a `<br>`. | `hints.rs`, `push_children` in `boxtree.rs` | ✅ |
| **E209-M9** | White space beside the content of an anonymous cell is a part of it (`white-space: pre`). | `boxtree.rs` | ✅ |
| **E209-M10** | What is absolutely positioned in an inline box of several lines is over all of them. The static position of a box of the top layer is the start of the initial containing block. An absolutely positioned table is as large as its rows, also between two insets. | `Walk::entries` in `paint/src/order.rs`, `layout_absolutes` in `block.rs` | ✅ |

WPT: 26,475 of 28,161 → 26,676 of 28,340. 179 tests that were switched off (45 testharness, 134 reftests) are on again, and 25 that
failed pass. `css/cssom/HTMLLinkElement-load-event-002` fails now with the binary of Epic 208 as well: a race, the baseline keeps it.

## Passed by accident before

- `CSS2/cascade/inherit-computed-001`: wants an inherited `currentcolor` border in the colour of the parent.
  `CSS2/borders/border-color-011` and `-012` want it in the colour of the element, as CSS Color 4 §4.4 does; these pass now.
- `css-masking/mask-image/mask-image-ib-split`: a block in an inline box is not masked with it. Both pages were empty as long as a
  border with a style alone had no width.

## Not done

- The width of a table with percentages that a `colspan` shares with fixed columns (`colspan-redistribution` 26).
- `max-height` and percentage heights of replaced boxes in a cell (`percent-height-replaced-in-percent-cell-*`).
- The caption of a table with `overflow: hidden` is clipped with it.
- `border-spacing` does not move in a `transition: all`; by its name it does.
- Text on a baseline between two pixels has soft edges, so one that covers another shows a rim of it
  (`css-position/static-position/htb-*`, `vlr-*`, `vrl-*`). Done in Epic 211.
- `overlay`, the computed style of `::backdrop`, the containing block of a relative inline box with blocks in it, static
  positions in vertical multi-column boxes, `max-height: fit-content` of an absolutely positioned box.
- A script in the page runs when all of the page has been parsed, so it sees what comes after it
  (`percentage-sizing-of-table-cell-children`). Done in Epic 210.
