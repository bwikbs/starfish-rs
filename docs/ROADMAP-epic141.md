# Roadmap — Epic 141: writing modes, flex, grid, ruby

Runs after Epic 138, beside Epics 139 to 144. What was left of writing modes,
flex, grid, alignment, logical properties and ruby: 83 reftests and 15
testharness tests. A few came from one line each; the large ones were subgrids
that only had columns, and boxes in a vertical writing mode, which had a height
of 0 unless a page gave them one.

## Where it stands

The failing tests of the area at the baseline, by the real runner: 41 of 83
reftests and 14 of 15 testharness tests pass now (subtests 20 → 53 of 54).

| Cause | Tests | Count |
|---|---|---|
| no `float` / `clear: inline-start`; `position: relative` on a float did nothing (M1) | `logical-values-float-clear-1`…`-3`, `-reftest`, `flexbox-align-self-horiz-004` | 5 |
| percentages, bases and factors in flex; parsing (M2) | `flexbox-column-row-gap-001`, `align-items-004`, `flexbox_display`, `table-item-flex-percentage-min-width`; testharness: `flex-*`, `checkbox-percentage-width-in-flex`, `grid-template-areas-*`, `direction-invalid`, … | 4 + 13 |
| subgrid without rows, line names, contributions, edges (M3) | `subgrid/auto-track-sizing-002`, `grid-gap-larger-001`, `placement-implicit-001`, `repeat-auto-fill-*` | 6 |
| static position in rtl, vertical and last-baseline grids (M4) | `grid-abspos-staticpos-*-last-baseline-003`, `-004` | 4 |
| one annotation for a whole `<ruby>` (M5) | `empty-ruby-text-container-float`, `ruby-dynamic-removal-003`, `ruby-span-001`, `abs-in-ruby-container`, `ruby-reflow-001-opaqueruby` | 5 |
| vertical boxes without a height; flex axes (M6) | `gap-00*-lr`, `-rl` (6), `flexbox-writing-mode-016`, `synthesize-vrl-baseline`, `grid-container-baseline-synthesized-*`, `orthogonal-cell-001`, `two-levels-of-orthogonal-flows-fixed`, …; testharness: `overflow-auto-006` | 15 + 1 |
| what containers measure (M7) | `grid-flex-spanning-items-001`, `whitespace-in-grid-item-001` | 2 |

Beyond the lists, pictures of all 3667 reftests that WPT has for `css-align`,
`css-flexbox`, `css-grid`, `css-logical`, `css-ruby` and `css-writing-modes`,
compared pixel by pixel with their references: 348 more are equal, 33 no longer
are (1539 → 1854). The large gains are `css-writing-modes` (240 → 397),
`css-grid` (459 → 562) and `css-flexbox` (769 → 827); `css-ruby` went from 46 to
40, for annotations that were missing on both sides are shown now.

## Design

- **M1** (`layout/src/block.rs`): the computed value keeps the logical keyword;
  `float_side` and `clear_sides` take a side by the direction of the containing
  block (`cb_rtl`). A float is placed where it would be without
  `position: relative`, then moved (`unmoved_margin_box`).
- **M2** (`layout/src/flex.rs`): a percentage gap is of the container's content
  box; `flex: 1` has the basis `0%`. A grid's percentage row gap is resolved
  once more when the height is known.
- **M3** (`layout/src/grid.rs`): `place_grid` places the items of a grid before
  any track is sized. `leaves` lists the items that size the tracks: a
  subgrid's own in place of it, with what the subgrids around them add at their
  edges. `hand_down` gives a subgrid its part of the tracks, less its edges; a
  track may come out below 0, which only moves the lines after it.
  `column_needs` (`intrinsic.rs`) does the same for a grid's own width.
  `SubgridLines` (style) keeps how many sets of names `subgrid` has. A gap of
  `normal` is `Length::Auto` now.
- **M4**: an item's place is mirrored at the end when the grid is rtl; nothing
  before that knows. `LayoutBox::grid_area` has the edges an abs child's lines
  name. `place_static_children` aligns on the axes of the writing mode and
  mirrors the result; a `safe` box that overflows goes to the start edge.
- **M5** (`layout/src/boxtree.rs`): `build_ruby` pairs bases and annotations in
  columns (inline-blocks) of an inline box. One pair alone stays the
  inline-block it was.
- **M6**: lines of a vertical box wrap in its height, else in that of the
  vertical box around it, else in the viewport's
  (`LayoutCache::viewport_height`); then the box is as high as its longest
  line. `layout_vertical_blocks` lays the children out twice where the height
  comes from them. Flex has one place that maps the axes: `main_is_horizontal`.
  All else in the algorithm already asked for the physical axis, so a row in a
  vertical writing mode takes the path of a column.
- **M7**: an image in a probe keeps its own width.

## Milestones

| # | What | Files | Check | Status |
|---|---|---|---|---|
| **E141-M1** | Logical floats; a relative float moves. | `style/src/{computed,properties}.rs`, `layout/src/{block,inline}.rs` | `logical-values-float-clear-*` | ✅ |
| **E141-M2** | Flex percentages, bases, factors; parsing. | `layout/src/{flex,grid,inline,table}.rs`, `style/src/{properties,cascade,grid}.rs`, `js/src/dom/{style,computed}.rs` | `css-flexbox` testharness | ✅ |
| **E141-M3** | Subgrid on both axes. | `layout/src/{grid,intrinsic}.rs`, `style/src/grid.rs` | `css-grid/subgrid/*` | ✅ |
| **E141-M4** | rtl grids; areas of abs children; static positions. | `layout/src/{grid,block}.rs` | `css-grid/abspos/*` | ✅ |
| **E141-M5** | Ruby columns. | `layout/src/boxtree.rs`, `style/src/{ua,hints}.rs` | `css-ruby/*` | ✅ |
| **E141-M6** | Lengths and flex axes in vertical writing modes. | `layout/src/{block,inline,flex,intrinsic}.rs` | `gap-*-lr`, `css-writing-modes/*` | ✅ |
| **E141-M7** | What flex and grid containers measure. | `layout/src/{flex,intrinsic,boxtree}.rs` | `grid-flex-spanning-items-001` | ✅ |
| **E141-M8** | Integration. | docs | `docs/WPT.md`, Epic 140–142, 144 | ✅ |

## Left

- `display: grid-lanes` (15 tests) is not known; `masonry` places items one
  column wide. Items over several tracks, rows, and its subgrids need a layout
  of their own.
- A grid does not follow a vertical writing mode: its columns stay horizontal
  (`subgrid/scrollbar-gutter-*`, `firefox-bug-1881495`). Unlike flex, `grid.rs`
  has no single place that maps the axes: columns are sized by content widths,
  rows by heights at those widths. It needs track sizing on logical axes.
- In vertical flow, margins do not collapse, lines do not go around floats, items
  on a line are not aligned with each other, `text-align` is `start`, and
  `sideways-rl` / `sideways-lr` and `text-combine-upright` are not known.
- `last baseline` is its fallback, the end; items in a grid are not aligned by
  their baselines at all.
- Ruby: annotations take room above the line even where the line height has it
  free; `ruby-position`, `ruby-align`, `display: ruby-*` and `::first-letter`
  through a ruby are not there. White space at the edge of a `<rb>` is lost.
- `getComputedStyle` writes a subgrid's track list as `none`.
- `elementFromPoint` goes in tree order, not in paint order
  (`hittest-overlapping-relative`): the walk in `js/src/dom/geometry.rs` needs
  the stacking order the painter has.
- `inline-flex-column-image-load`: the PNG in the test has a wrong checksum,
  which our decoder refuses; the layout is right with an intact image.
- `flexbox_fbfc2` and `flexbox_item-clear` differ from their references by one
  level in the text of a box with `overflow: hidden`; `overflow-area-003` counts
  a relative item's move and the padding (overflow, Epic 142);
  `bidi-isolate-009` is bidi, `synthesized-baseline-table-cell-001` table cells.
- No longer equal: nine tests that were because neither side did anything. Seven
  need what is above (`row-subgrid-grid-gap-010`, `-011`, `available-size-011`,
  `margin-collapse-vrl-034`, `text-combine-upright-compression-005`,
  `ruby-intra-level-whitespace-003`, `ruby-reflow-001-transparentruby`),
  `ruby-justification-001` ruby alignment, and
  `ruby-line-break-suppression-005` a line break before a word with a soft
  hyphen that a `<span>` has as well.
- `text-spacing-trim-quote-001` in `vertical-rl` (4) passed on main because both
  sides were off the page (Epic 140). They show now, and the half-width opening
  mark of vertical text is not where its reference has it.
- `min-height` / `max-height: min-content` on an item of a column flex container
  is still no limit (Epic 135 has it for other boxes).
