# Epic 135 — box sizing

**Why**: box sizing has several small rules the engine did not follow. A size
that is not valid was used, grid items ignored `order`, `min-content` and
`max-content` did not limit a height, and an image with a percentage size gave
the wrong width to the box around it.

## Where it stands

The area is `css/css-sizing`, `css/CSS2/normal-flow`, `css/css-flexbox` and
`css/css-grid/grid-items`: 77 failing tests at the baseline, one of them
already passing at the E132-M2 binary.

| Cause | Tests | Count |
|---|---|---|
| a negative `width` / `height` / `min-*` / `max-*` is used, not dropped | `max-height-001`…`-078` (8), `height-089`, `max-width-089` | 10 |
| `flex: 0 0 4`: the third number is ignored, the rest is used | `flexbox_flex-0-{0,1}-{1,N}-unitless-basis` | 4 |
| grid auto-placement does not follow `order` | `grid-order-…`, `grid-inline-order-property-auto-placement-001`…`-005` | 10 |
| `min-height` / `max-height: min-content` do nothing | `block-size-with-min-or-max-content-2`…`-7` | 6 |
| replaced elements with a percentage size in an intrinsic width | `intrinsic-percent-replaced-005`, `-007`, `-012`…`-014`, `-032`, `-dynamic-005`, `-007` | 8 |
| the flex base size of an image holds its `min-width` already | `flex-aspect-ratio-img-row-007`, `-column-012` | 2 |

## Design

- **M1** (`style/src/properties.rs`): `as_sizing` refuses a negative
  dimension, so the declaration is dropped. The result of a math function is
  still taken (it is clamped at layout). In `flex`, a third number is the
  basis only when it is 0; any part that is not valid drops the declaration.
- **M2** (`layout/src/flex.rs`, `grid.rs`): the stable sort by `order` of a
  flex container is a function now (`sort_by_order`), and grid calls it before
  it places its items. Painting follows, as it walks the sorted children.
- **M3** (`layout/src/block.rs`): when a box has a definite height (or one
  from `aspect-ratio`) and a content keyword as a limit, `content_limits`
  lays out a copy with automatic heights at the same width, and puts the
  height found in place of the keyword. With an automatic height the keyword
  has no effect, and nothing is measured. Tables keep their own rules.
- **M4** (`layout/src/intrinsic.rs`, `block.rs`, `inline.rs`): the probe for
  min-content and max-content widths gets the definite height of the box. That
  is the height which `top` and `bottom` give an abs box, or a height whose
  percentage padding is taken of the real containing block, not of the probe
  width. In the max-content probe a percentage `width` of a replaced element
  is `auto`; in the min-content probe it is 0 already.
- **M5** (`layout/src/flex.rs`): the content size of a replaced flex item is
  found without the limits of its main axis. They are applied to the
  hypothetical size, as for other items.

## Milestones

| # | What | Files | Check | Status |
|---|---|---|---|---|
| **E135-M1** | Negative sizes and unitless `flex` bases are invalid. | `style/src/properties.rs` | `max-height-*`, `flexbox_flex-0-*` | ✅ |
| **E135-M2** | `order` in grid. | `flex.rs`, `grid.rs` | `grid-order-property-*` | ✅ |
| **E135-M3** | Content keywords limit a height. | `block.rs` | `block-size-with-min-or-max-content-*` | ✅ |
| **E135-M4** | Replaced percentages in intrinsic widths. | `intrinsic.rs`, `cache.rs`, `block.rs`, `inline.rs`, `table.rs`, `flex.rs` | `intrinsic-percent-replaced-*` | ✅ |
| **E135-M5** | Flex base size of a replaced item. | `flex.rs` | `flex-aspect-ratio-img-*` | ✅ |
| **E135-M6** | Integration: every list against `tests/wpt/baseline/`; bench; HANDOFF. | docs | `docs/WPT.md`, Epic 133–138 | ✅ |

## Left

- **Floats side by side in a shrink-to-fit box.** `content_extent` takes the
  widest float, not the sum of the floats, so a floated or abs box with
  several floats in it is one float wide. No test in this area shows it (the
  references have the same mistake), but real pages do. It belongs together
  with the work on floats (Epic 133, `intrinsic-size-float-and-line`).
- **Flex in vertical writing modes**: `gap-{001,002,005}-{lr,rl}`,
  `flexbox-writing-mode-016`, `synthesize-vrl-baseline`. The flex code has
  only physical axes; this needs an architecture change.
- `flexbox-flex-basis-content-004a` / `b`: the height of a column item is
  probably measured at the width of the container, not at the item's own fit-content
  width.
- `max-height-applies-to-005`, `-006`, `width-applies-to-006`: backgrounds of
  table columns, a matter of tables.
- `block-in-inline-*`: inline layout (Epic 134).
- `table-item-flex-percentage-min-width`: a table as a flex item with a
  percentage `min-width` is far too wide; probably the probe width again.
- The other failures are one cause each, not studied further.

## Results (M6)

- `docs/WPT.md`, Epic 133–138: `css_css-sizing`, `css_css-flexbox`,
  `css_css-grid`, `css_CSS2` reftests; no loss.
