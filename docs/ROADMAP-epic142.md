# Roadmap — Epic 142: columns, containment, clip edges

Runs beside Epics 139 to 144. A multi-column box put its block children whole
into its columns, and text without blocks was one column. `contain: paint` cut
nothing, `overflow-clip-margin` was unknown, and `contain: size` was only a
height of 0.

## Where it stands

The failing tests of `css-multicol`, `css-break`, `css-contain`, `css-overflow`,
`css-position/sticky` and `CSS2/floats-clear` in the lists: 73 reftests and 9
testharness tests.

| Cause | Tests | Count |
|---|---|---|
| `overflow-clip-margin` unknown, paint containment without a clip, content of a layout-contained box scrolled to (M1) | `overflow-clip-margin-002`, `-011`, `-mul-column-*`, `contain-layout-overflow-*`, `contain-paint-ignored-cases-ruby-containing-block-001` | 7 |
| transforms not in the scrollable overflow (M2) | `scrollable-overflow-transform-*`, `overflow-abpos-transform`, `overflow-inline-transform-relative` | 5 |
| columns of whole blocks (M3) | `floats-clear-multicol-*`, `multi-line-row-flex-fragmentation-083*`, `widows-orphans-*`, `out-of-flow-in-multicolumn-094`, `-096`, `float-009`, `multicol-span-all-*`, `balance-grid-container`, `multicol-nested-033`, `multicol-rule-nested-balancing-003`, `subpixel-column-rule-width` | 26 |
| `contain: size` on tables, and only on heights (M5) | `contain-size-006`, `-012`, `-012b`, `contain-size-select-elem-00[345]` | 6 |
| fixed by the merge with Epics 140 and 141 | | 4 (net) |
| not fixed (see Left) | | 30 + 4 |

Outside of the lists, of all reftests with a match in `css-multicol` and
`css-break` (1344, rendered by both binaries and compared pixel by pixel),
849 are equal, 221 before; of those in `css-contain`, `css-overflow` and
`css-position/sticky` (1008), 652, 524 before.

## Design

- **M1** (`LayoutBox::clip_edge`, `contained`, `overflow` in `layout/src/lib.rs`):
  one clip edge for paint, hit testing and the scrollable overflow: the padding
  box, or what `overflow-clip-margin` makes of it; a scroll container only gets
  smaller by it. Paint containment is an `overflow: clip` of a box that has none.
  Paint and layout containment make a stacking context. A contained box in which
  nothing sticks out has no clip layer (`shown_within`).
- **M2** (`LayoutBox::reach`): the transforms below a scroll container are
  carried along, so it scrolls to where a box is seen.
- **M3** (`layout/src/multicol.rs`): what is between two spanners is laid out by
  `layout_block_children` as one long column. `parts` then finds the cuts:
  `higher` moves the end of a column up to where it may be (lines with `orphans`
  and `widows`, monolithic boxes, `break-*`), `resume` says where the next one
  starts (margins at a break are dropped, but below a forced one). `columns`
  looks for the least height at which the content fits. `split` parts the boxes:
  a block over a break is two boxes of the same element, `trim` leaves each its
  share of border, padding and height. Before that, absolutely positioned boxes
  with a containing block in the column are placed (`put_absolutes`), floats leave
  their lines, and relative offsets are taken back. The gaps go to the painter in
  `LayoutBox::column_rules`. A multi-column box in a column is laid out again when
  it reaches over the end of that column: `plan_rows` leaves in
  `LayoutCache::rows` where the column ends, and `rows` fills its columns row by
  row, so that the cut around it is between two rows. The measurements are
  emptied when the rows change. `LayoutBox::source` keeps the children for
  another layout.
- **M4**: a relatively positioned float moves after it has its place; the code is
  Epic 141's (`unmoved_margin_box`), which fixed the same.
- **M5** (`ComputedStyle::size_contained`): the content counts for no width
  (`contain: size`, `inline-size`, `container-type`) or height, but `min-height`
  does. Tables are left out. A box with layout containment has no baseline.
  `contain` on the root or the body stops what the body gives to the canvas and
  the window.

## Milestones

| # | What | Files | Check | Status |
|---|---|---|---|---|
| **E142-M1** | `overflow-clip-margin`; `contain: paint` and `content-visibility` clip; stacking contexts. | `layout/src/lib.rs`, `paint/src/display.rs`, `style/src/{computed,properties,serialize}.rs`, `js/src/dom/geometry.rs` | `overflow-clip-margin-*`, `contain-paint-*` | ✅ |
| **E142-M2** | Transforms in the scrollable overflow. | `layout/src/{lib,rects}.rs` | `scrollable-overflow-transform-*` | ✅ |
| **E142-M3** | Columns cut out of one long column; `break-*`, `orphans`, `widows`; nested spanners; rules. | `layout/src/{multicol,intrinsic,rects,block}.rs`, `paint/src/display.rs`, `style/src` | `css-multicol`, `css-break` | ✅ |
| **E142-M4** | Relatively positioned floats (merged into E141-M1). | `layout/src/block.rs` | `float-with-relpos-and-transform` | ✅ |
| **E142-M5** | Size containment of widths, `min-height`, `inline-size`; no baseline; the canvas. | `style/src/computed.rs`, `layout/src/{block,intrinsic,inline}.rs`, `paint/src` | `contain-size-*`, `contain-inline-size-*` | ✅ |
| | | | | |

## Left

- One cut goes through everything side by side; a background over a break starts
  anew, `box-decoration-break: clone` is not known. That needs a tree of
  fragments.
- A nested multi-column box is laid out at most five times; when the columns
  around it still change then, its rows can miss their ends by a little.
- Columns of no width (a gap wider than the box) in columns of no width, and
  content after columns that had no height left, lie on each other.
- `offsetWidth` and `offsetHeight` of a cut block are those of its first part;
  `getClientRects` has all.
- The columns of a box in a vertical writing mode are one.
- A block around a spanner has its margins, borders and padding twice, and its
  `opacity` is not on the spanner (`spanner-in-opacity`).
- `position-sticky-top-002` and the like, and `position-sticky-fractional-offset`:
  the boxes are where they should be, but one at a fraction of a pixel is painted
  with soft edges, where browsers move backgrounds to whole pixels. That is the
  painter's, for every box.
- `position-sticky-on-minimum-scale`: a page scale from `<meta name=viewport>`.
- `overflow-clip-margin` on an `<svg>`; `contain: size` on images; ruby boxes of
  their own (`contain-paint-005`, `-006`, `-008`).
- `contain: style` and `contain-intrinsic-size` are not looked at.
- `align-content` on blocks (`align-content-block-overflow-000`): the boxes that
  show it were outside of the picture while the columns were wrong.
- `line-clamp` (6 tests) is done by the inline pass, which was Epic 140's.
- `css-break/background-image-001`, `-002`: columns in a vertical writing mode;
  they were equal while such boxes had no height (Epic 141).
- The tests for scroll bars that take space; ours are overlays.
