# Roadmap — Epic 132: static position in flex and grid containers

Runs after Epic 131. An absolutely positioned child of a flex or grid
container whose insets are `auto` sits at its static position: where it
would be as the container's sole item (Flexbox §4.1: in the content box, by
`justify-content` and `align-self`; Grid §10.2: in a grid area on the
content edges, by `justify-self` and `align-self`). Flex and grid layout
skipped such children, so they went to their containing block's origin:
the start of a positioned container's padding box, or the page's corner.
`<overflow-position>` (`align-self: safe end`) did not parse either.

## Where it stands

Measured at the E131-M1 commit (the integration of Epic 131 and 132 is one run of every list, at E132-M1):

| List | Tests | Fail | What is wrong |
|---|---|---|---|
| reftest `css_css-grid` | `grid-abspos-staticpos-align-*` (not the baseline ones) | 15 | no static position, no alignment |
| reftest `css_css-flexbox` | `flex-abspos-staticpos-justify-self-001`, `-margin-001`…`-003`, `position-absolute-containing-block-001`, `-002` | 6 | the same |
| reftest `css_css-align` | `align-items-static-position` | 1 | the same |

## Design

- **M1** (`layout/src/block.rs`, `boxtree.rs`): once a flex or grid
  container's size is final, each abs / fixed child gets the container's
  content box as its static area (`static_align`: its size, and per axis
  0 / 0.5 / 1 for start / center / end from the container's and its own
  alignment) and its origin as static position (`oof_on_line`). When the
  box is placed, an axis with both insets `auto` takes the static position
  moved by the area's free space times that fraction. A grid child with
  `grid-row` / `grid-column` lines and containers in a vertical writing
  mode keep the old placement.
- `align-*` / `justify-*` accept `safe` / `unsafe` before a position.

## Milestones

| # | What | Files | Check | Status |
|---|---|---|---|---|
| **E132-M1** | Plan; static position aligned in flex and grid; `safe` / `unsafe`. | `block.rs`, `boxtree.rs`, `style/src/properties.rs` | `grid-abspos-staticpos-*`, `flex-abspos-staticpos-*` | ✅ |
| **E132-M2** | Integration: every list against `tests/wpt/baseline/`; example; bench; HANDOFF. | docs | no loss | |
