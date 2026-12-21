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

Measured at the E131-M1 commit. One run of every list serves the integration
of both Epic 131 and 132.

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
| **E132-M2** | Integration: every list against `tests/wpt/baseline/`; example; bench; HANDOFF; `safe` falls back to `start`. | `computed.rs`, `properties.rs`, `flex.rs`, `grid.rs`, `block.rs`, docs | `flex-abspos-staticpos-align-self-safe-*` | ✅ |

## Results (M2)

- Reftests: `css_css-grid` 163 → 177 / 222, `css_css-flexbox` 480 → 487 /
  517, `css_css-align` 8 → 9 / 14, `css_css-display` 78 → 79 / 93;
  testharness: `css_css-flexbox` and `css_css-grid` +1 each. One test that
  passed by accident is lost (`docs/WPT.md`, Epic 131, 132).
- `docs/examples/e132.html`; golden unchanged; the other checks as in
  Epic 131.

## Found and fixed during the epic

- M1 parsed `safe` but aligned as `unsafe`; `safe-001` and `-002`, which had
  passed because `safe` did not parse, showed it. `safe end` and `safe
  center` are values of their own now, `start` where the box overflows, in
  flex, grid and static positions (M2).

## Left

- Grid children with `grid-row` / `grid-column` lines, containers in a
  vertical writing mode, `direction: rtl` and last baselines (the
  `shortcut:` at `place_static_children`).
- In a reversed flex container an overflowing `safe` item is at the main
  start edge, not at `start`.
