# Roadmap — Epic 213: grid lanes

`display: grid-lanes` (CSS Grid 3), in place of the old `grid-template-rows: masonry`.

| Milestone | What | Where | ✅ |
|---|---|---|---|
| **E213-M1** | `display: grid-lanes` and `inline-grid-lanes`, `grid-lanes-direction`, `grid-lanes-pack`, `fit-tolerance` (also as `flow-tolerance`). Items go to the shortest lane, lanes are columns or rows, both ways round; `dense` fills what was skipped. | `layout/src/grid/lanes.rs` | ✅ |
| **E213-M2** | Tracks are those of any grid, sized as if an item to place were at every line it could start at. | `place_lanes`, `fill_lanes` in `grid.rs` | ✅ |
| **E213-M3** | `repeat(auto-fill, auto)` and other tracks sized by their items in an auto-repeat, in lanes. Beside an auto-repeat only tracks of a definite size are valid. In any grid an image with a width in percent counts with its natural one for the tracks. | `hypothetical`; `track_list` in `style/src/grid.rs` | ✅ |
| **E213-M4** | Shrink-to-fit widths of lanes. | `grid_extent`, `column_needs` in `intrinsic.rs` | ✅ |
| **E213-M5** | Alignment on the stacking axis; the baselines of the container. In any grid or flex container an `inline-block` item is a block, so the underline around it goes through its text. | `free_after`; `line_baseline` | ✅ |
| **E213-M6** | Subgrids in lanes: what is in one to place counts in every track it could be in. In any grid, the difference in gaps of subgrids in each other adds up, and an empty one counts at each of its tracks. Items in the same tracks are sized as one, which keeps many items by many lanes in memory. | `Anywhere` in `lanes.rs`; `size_tracks` | ✅ |

WPT: 27,983 of 29,615 → 28,531 of 30,151. 536 tests are on that were switched off (472 of the 556 reftests of grid lanes,
among others), 15 that failed pass, three that passed by accident fail: `column-auto-repeat-006`, `column-auto-repeat-auto-008`
and `row-auto-repeat-006`, whose lanes were blocks as wide as what is around them.

## Not done

- The `grid-lanes` shorthand: only tentative tests have it, the specification does not.
- `contain-intrinsic-size`, which no layout here knows; fragmentation of lanes; aligning by the baselines of vertical text along a row.
- `dense` with `fill-reverse`: the tests want another lane after an item went into a space, for which the text has no rule.
- For which tracks of an `auto-fit` are empty, the first ones are taken as filled, as the tests have it; the text can also mean
  the first free ones.
- An item with a size is not stretched, though the references of `alignment/*-003` show it so.
- Rows are not limited by the automatic minimum of their items (`minmax(auto, 0)`), and a flexible row does not get its second
  pass; this is so in every grid here.
- An `auto-fill` of lanes with `min-height` over `height`, or `min-width` or `max-width` in percent, has too few repetitions;
  the latter in any grid.
- What the gaps of an empty subgrid in another ask of the tracks (`gap/*-subgrid-grid-gap-013`, `-014`).
