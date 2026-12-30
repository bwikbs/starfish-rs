# Roadmap — Epic 202: alignment in grids

A grid put its columns side by side whatever its writing mode, took `align-items: baseline` for `start`, and dropped
`self-start` and `self-end`.

| Milestone | What | Where | ✅ |
|---|---|---|---|
| **E202-M1** | `align-items: baseline`: the items of a row stand on one baseline, and the row is as high as that needs. | `by_baseline`, `measure_item_baseline`, `layout_grid` in `crates/layout/src/grid.rs` | ✅ |
| **E202-M2** | A grid of a vertical writing mode: its columns run down, its rows are side by side (from the right in `vertical-rl`), and without a width it is as wide as its rows. | `layout_vertical_grid`, `lay_out_item`, `runs_down` in `crates/layout/src/grid.rs` | ✅ |
| **E202-M3** | `self-start` and `self-end` go by the writing mode of the item; `left` and `right` in `justify-self` and `justify-items` are those of a line, and no values of `align-*`. In grids, flex containers and for the static position of their absolutely positioned children. `last baseline` in grids. | `own_side` in `crates/layout/src/grid.rs`, `AlignSelf::or` in `crates/style/src/computed.rs` | ✅ |

WPT: 25,193 of 26,894 → 25,454 of 27,157. 169 testharness tests and 94 reftests that were switched off are on again, two
reftests more pass.

Four reftests do not pass any more, whose two sides were wrong in the same way before:

- `grid-container-scrollbar-vertical-lr-001.html` and `-rl-001.html`: the reference has blocks with vertical lines and a
  child of `width: 100%`, which fill the page here where they should be as wide as their text.
- `self-baseline/grid-self-baseline-vertical-lr-003.html`: its reference has floats in such a block, which are not laid
  out as floats.
- `subgrid/subgrid-baseline-003.html`: an item in a subgrid does not share the baselines of the rows outside.

## Not done

- Baselines on the row axis, which items with vertical lines have, and in vertical grids; those of items with a percentage
  height, which act as `start`; those shared with the items of a subgrid.
- A subgrid of a vertical writing mode in a horizontal grid takes the tracks of the same name, not those of the other
  axis; in a vertical grid `subgrid` is `none`. A masonry grid of a vertical writing mode is laid out as a horizontal one.
- The intrinsic width of a vertical grid takes the items as if without `repeat(auto-fill)` in its rows.
- In a vertical grid, percentages of margins and paddings are of the width of the area, not of its height.
- `safe` is not kept with `self-start`, `self-end`, `left` and `right`; `last baseline` in a flex container is the end.
- `justify-content: left` and `right` are the start and the end, with `direction: rtl` too.
