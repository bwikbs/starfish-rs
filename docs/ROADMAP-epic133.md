# Roadmap — Epic 133: floats and positioned boxes

Runs beside Epics 134 to 138, after Epic 132. The failing reftests of
`css/CSS2/floats`, `floats-clear`, `css/CSS2/positioning` and
`css/css-position` come down to a few rules that block layout left out:
where a box with `auto` insets sits, what `direction: rtl` changes, and
that content must be clear of the floats along all of its height.

## Where it stands

Measured with the old binary (E132-M2) over the 62 tests of these four
directories that failed at the last baseline; all 62 still did.

| Cause | Tests | Count |
|---|---|---|
| Static position among blocks: no floats, no `text-align`, no rtl | `inline-level-absolute-in-block-level-context-*` (9), `position-absolute-dynamic-static-position-floats-001`…`-003`, `absolute-non-replaced-width-002`, `-012`, `abspos-024`, `abspos-block-level-001` | 16 |
| In a rtl containing block the right side gave way, not the left | `absolute-non-replaced-width-005`, `-007`, `absolute-replaced-width-071`, `-076`, `position-relative-010`, `-038`, `relpos-calcs-006`, `right-113` | 8 |
| `clear` on a float was ignored; a too wide float always went down | `clear-002`, `floats-placement-005`, `floats-zero-height-wrap-001`, `-002`, `zero-width-floats`, `floats-rule3-outside-left-001`, `-right-001` | 7 |
| A box with its own flow looked only at the floats at its top edge | `floats-wrap-bfc-003-left-table`, `-right-table`, `-004`, `floats-wrap-bfc-with-margin-010`, `floats-wrap-top-below-bfc-001r`, `-002l`, `-002r`, `-003l`, `-003r` | 9 |
| So did a line, by the block's `line-height`; none went below the floats | `floats-wrap-top-below-inline-002l`, `-002r`, `-003l`, `-003r`, `float-no-content-beside-001`, `float-nowrap-9` | 6 |
| Max-content widths did not add up floats | `intrinsic-size-float-and-line` | 1 |
| Not fixed, see "Left" | | 15 |

## Design

- **M1** (`block.rs`, `inline.rs`): an abs / fixed child among blocks whose
  specified `display` is inline-level gets the place where it would start an
  empty line: between the floats at that height, by `text-align`. In a rtl
  container the right edge of the box is at its static position
  (`static_align` with a size of 0 and fraction 1), and shrink-to-fit
  measures the room to the left of it. A block-level one on a line is at the
  start edge, not where the line's content starts.
- **M2** (`block.rs`, `boxtree.rs`, `table.rs`): `cb_rtl` on an in-flow child
  says that its containing block is rtl; its left margin then takes what is
  over. `layout_absolutes` carries the direction with each containing block,
  and `relative_offset` lets `right` win. In rtl, `text-indent` comes off the
  right end of the line, where the line starts. An abs child of a vertical
  block now has a static position, too.
- **M3** (`block.rs`): `place_float` starts below the floats that `clear`
  names. A float with none before it on its side goes down only when it would
  run into a float of the other side.
- **M4** (`block.rs`): `beside_floats` lays the box out, looks at the floats
  along the height it came out with, and tries again in less room or further
  down. `flow_top` keeps where that ended, for partial layout.
- **M5** (`inline.rs`): `fit_lines` runs `break_lines` until every line is
  clear of the floats along its own height; it keeps per line how far down it
  is and how high its band is. Only a container that wraps moves a line
  with too wide content below the floats (`css-text/white-space/pre-float-001`). A float on a line counts
  the text after it up to the next break when it looks for room there.
- **M6** (`intrinsic.rs`): without it M5 sends the text of a shrink-to-fit box
  below its own float. Floats add up until one clears them, and with the line
  or the box with a flow of its own that follows them.

## Milestones

| # | What | Files | Check | Status |
|---|---|---|---|---|
| **E133-M1** | Static position beside floats, by `text-align`, in rtl. | `block.rs`, `inline.rs` | `inline-level-absolute-in-block-level-context-*` | ✅ |
| **E133-M2** | `direction: rtl` of the containing block. | `block.rs`, `boxtree.rs`, `table.rs`, `flex.rs`, `grid.rs`, `inline.rs`, `lib.rs` | `position-relative-010`, `absolute-replaced-width-071` | ✅ |
| **E133-M3** | `clear` on floats; floats that stick out. | `block.rs` | `clear-002`, `floats-rule3-outside-*` | ✅ |
| **E133-M4** | Boxes with their own flow beside floats. | `block.rs`, `boxtree.rs` | `floats-wrap-bfc-*`, `floats-wrap-top-below-bfc-*` | ✅ |
| **E133-M5** | Lines beside floats. | `inline.rs` | `floats-wrap-top-below-inline-*` | ✅ |
| **E133-M6** | Floats in max-content widths. | `intrinsic.rs` | `intrinsic-size-float-and-line` | ✅ |
| **E133-M7** | Integration: every list against `tests/wpt/baseline/`; bench; HANDOFF. | docs | `docs/WPT.md`, Epic 133–138 | ✅ |

## Left

- `floats-clear-multicol-*` (4): floats are not cut at column ends; needs
  fragmentation of floats.
- `position-absolute-semi-replaced-stretch-*` (2): form controls do not
  stretch between two insets.
- `nested-inline-abspos-child*` (2): the box is too high up by a paragraph
  margin; not looked into.
- `float-root`: a floated root element. `position-fixed-scroll-nested-fixed`:
  a fixed box in a fixed scroll container.
  `adjoining-float-nested-forced-clearance-002`: margins and a nested
  clearance.
- `floats-143` and `floats-147` differ from their references in a pixel or two
  at the edge of a glyph. `abspos-width-001` (a table with nothing but white
  space, 100% wide in a shrink-to-fit box) and `position-relative-013` (a
  relative cell with `top: 100%`) are not looked into.
- A block-level box in a multi-column or vertical container keeps the old
  rules in rtl, and an abs box in a vertical-rl block starts at its left edge.
- `css-ruby/empty-ruby-text-container-float` no longer passes: `<rtc>` is laid
  out in the ruby base, so a float in it now makes the base wider (M6). It needs
  annotation containers.

## Results (M7)

- `docs/WPT.md`, Epic 133–138: `css_CSS2` and `css_css-position` reftests.
  Lost: `empty-ruby-text-container-float` (see there).
- A page of 300 floats renders as fast as before (`docs/BENCH.md`).
