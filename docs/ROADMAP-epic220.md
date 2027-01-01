# Roadmap — Epic 220: `margin-trim`

A container can take off the margins of what is in it where they meet its edges, so that the space between children does not also lie before the first and after the last one (CSS Box 4 §4.3).

| Milestone | What | Where | ✅ |
|---|---|---|---|
| **E220-M1** | The values: `none`, `block`, `inline` or both, or any of the four sides; shortest form as computed. | `style/src/margin_trim.rs` | ✅ |
| **E220-M2** | Block containers: the margins that collapse at the start and the end, also those of boxes inside and of empty boxes. A trimmed margin is 0 for all that reads it, `getComputedStyle` too. | `trim` in `layout/src/margins.rs`; `LayoutBox::margins_off`, `style_of` | ✅ |
| **E220-M3** | Flex containers: the first and last item of each line, and the items of the first and last line. A line has room for an item whose last margin is trimmed. | `Trim` in `layout/src/flex.rs` | ✅ |
| **E220-M4** | Grids: the items on the first and last row and column, without those that `auto-fit` collapses. | `trim_items` in `layout/src/grid.rs` | ✅ |

WPT: 29,802 of 31,404 → 29,910 of 31,511. 107 tests are switched on, one more passes that failed, and none is lost.

## Not done

- A box with `clear` below a float still counts as the first one: its margin is trimmed, though it does not meet the edge.
- The items of grid lanes, and those of a subgrid at the edges of the grid around it.
