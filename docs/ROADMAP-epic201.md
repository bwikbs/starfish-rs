# Roadmap — Epic 201: a grid tells its tracks

`getComputedStyle(el).gridTemplateColumns` gave what was declared, without line names and `repeat()`, where browsers give
the tracks the grid has (`200px 200px`): a page that counts its columns that way got it wrong. Making that right showed
where the tracks themselves were not.

| Milestone | What | Where | ✅ |
|---|---|---|---|
| **E201-M1** | `grid-template-columns` and `-rows` of a grid with a box are its tracks: used sizes, implicit ones too, with the names of the template. Without a box they are the list as computed, with names, auto-repeat and `subgrid`. | `AxisTracks` in `crates/layout/src/grid.rs`, `used_tracks` and `template` in `crates/style/src/serialize.rs` | ✅ |
| **E201-M2** | Which tracks there are: empty `auto-fit` tracks collapse with their gaps wherever they are, rows too; `min-height` and `max-height` count for the repetitions; tracks before the first line; an item over several tracks has what `space-between` puts there. | `size_open`, `Limit`, `before_first` in `crates/layout/src/grid.rs` | ✅ |
| **E201-M3** | Grammar and specified values: names keep their case, `4 5`, `1.0` and `2 span a` are no lines, `a` is not `1 a`, areas are rectangles, `minmax(-1px, auto)` and two sets of names at a line are invalid. `grid` and `grid-template` are split into their longhands and written from them. | `crates/style/src/grid.rs`, `shorthands.rs` | ✅ |
| **E201-M4** | An absolutely positioned box in an item of a grid that is its containing block is in the area its lines name, as a child is; without lines it starts at the padding edge. Percentage rows of a grid without a height are of the height it has with them `auto`. | `areas_below`, `layout_grid` in `crates/layout/src/grid.rs` | ✅ |

WPT: 25,091 of 26,792 → 25,193 of 26,894: 102 testharness tests that were switched off are on again, one reftest more
passes. One does not any more: `grid-lanes-percentage-rows-indefinite-height-001.html` passed because its reference, a
grid with percentage rows, was as wrong as the test itself, which needs `display: grid-lanes`.

## Not done

- Baseline alignment in grids, `self-start` and `left` as kinds of their own, items of vertical writing modes: next.
- A grid has at most 1,000 tracks on an axis; `grid-limits-001.html` asks for 20,000.
- `repeat(2, 1px)` is written out in the computed value of an element without a box, as the engine keeps the list so.
- The intrinsic width of a grid with `repeat(auto-fill)` takes its items as if in one column.
- `repeat(auto-fill, auto)` is taken, as the draft of Grid 3 has it, but gives one repetition; the tests of Grid 2 want it
  refused.
- `grid-template` and `grid` as computed values do not use the tracks as laid out.
- `calc()` as the number of a line, escapes in line names, and the animation of track lists with other than equal lists.
