# Roadmap — Epic 214: gap decorations

`row-rule` and `column-rule` in the gaps of grids, flex containers and columns (CSS Gaps 1), and columns that go on in a row
below (`column-height`, `column-wrap`, CSS Multicol 2), which its tests need.

| Milestone | What | Where | ✅ |
|---|---|---|---|
| **E214-M1** | The properties: `row-rule-*`, `column-rule-*` and the `rule-*` that set both; lists with `repeat()`, also `repeat(auto, …)`, for width, style and color; `*-break`, `*-inset-*`, `*-visibility-items`, `rule-overlap`; as text and between two values. | `style/src/gap_rules.rs` | ✅ |
| **E214-M2** | Where the lines go. What lays a container out tells its gaps, cut where others meet them; these parts are joined and their ends moved as the properties ask for. | `layout/src/gaps.rs`; `grid.rs`, `flex.rs`, `multicol.rs` | ✅ |
| **E214-M3** | They are drawn over the background of the container and under what is in it, and scroll with that. | `emit_gap_lines` in `paint/src/display.rs` | ✅ |
| **E214-M4** | `column-height`, `column-wrap`, the third value of `columns`, the row gap between rows of columns. A column with nothing in it has no rule beside it; invalid values of `column-width`, `column-count`, `column-fill` and `column-span` are dropped; `getClientRects()` has a rectangle for each column also without a `column-rule`. | `OwnRows` in `multicol.rs` | ✅ |

WPT: 28,531 of 30,151 → 28,929 of 30,548. 397 tests are on that were off or in no list (259 reftests, 138 testharness.js files), two that
failed pass, and `grid-gap-decorations-visited-alpha-clamp`, which passed because no rule was drawn, fails.

## Not done

- Lines in the gaps of grid lanes, for which there are no tests.
- Fragmentation: the lines of a grid or flex container that goes on in the next column, as such a container is not cut
  (`*/fragmentation/`), and rows of wrapped columns that are themselves in columns (`column-height-007`, `-008`, `-025`,
  `-027` to `-029`).
- Forced breaks in rows of balanced columns with something higher than the row after them (`column-height-024`).
- `:visited` styles of a rule (`grid-gap-decorations-024`, `-025`, `-027`, `visited-alpha-clamp`), as `:visited` never matches.
- `row-gap: thin` and the like, which the draft has and no test does.
- `::column`; `column-fill: balance-all` is read as `balance`.
- A color keeps 8 bits for each part, so `color-mix()` in a rule is told as `rgb()`.
- Under 1px, a `column-height` counts as 1px for what goes in a row, not for where the next one is.
