# Roadmap — Epic 119: `aspect-ratio`

Runs after Epic 118. The `css_css-sizing` reftest list is the largest
failing sizing list (182 / 288), and 86 of its 106 failures are
`aspect-ratio/`; `css_css-flexbox` fails 13 more. `aspect-ratio` is what
pages use for video embeds, image cards and square avatars, and today it
works only for a box with a definite `width` (or `height`) and nothing
else: `auto <ratio>` is dropped, `box-sizing` is ignored, a box whose
width fills its container gets no height, and flex / grid / abspos / the
intrinsic sizes do not see it.

## Where it stands

Measured at `7afb36189` (after Epic 118), the failing `aspect-ratio` tests:

| Group | Fail | What is wrong |
|---|---|---|
| `block-aspect-ratio-*` | 22 | `auto <ratio>` dropped; `box-sizing` ignored; no height when the width is `auto`; no automatic content-based minimum height; min / max sizes not transferred through the ratio; a definite (percentage) height gives no width |
| `flex-aspect-ratio-*` (+ 13 in `css_css-flexbox`) | 24 | the flex base size, the automatic minimum size and the cross size of a flex item with a ratio |
| `grid-aspect-ratio-*` | 12 | grid items and containers with a ratio: track sizes, stretch, automatic minimum |
| `intrinsic-size-*` | 10 | the min- / max-content contribution of a box with a ratio and a definite height |
| `abspos-*` | 9 | an absolutely positioned box with a ratio |
| others (`percentage-resolution`, `replaced-element`, `fieldset-element`, `auto-margins`) | 9 | percentage heights, replaced elements' `auto <ratio>`, `<fieldset>` |

## Design

CSS Sizing 4 §5:

- **The value (M1)**: `aspect-ratio` keeps `auto` with the ratio
  (`auto && <ratio>`): a replaced element with a natural ratio uses that,
  anything else the given ratio. A bare `<ratio>` applies to the box
  `box-sizing` names; with `auto` it applies to the content box.
- **Block boxes (M1)**: a block with an `auto` height and a ratio gets its
  height from its used width, `auto` width included; its automatic minimum
  height (`min-height: auto`, overflow `visible`) is its content height, so
  content taller than the ratio grows the box. A definite height (a length
  or a percentage of a definite height) and an `auto` width gives the width.
- **Transferred sizes (M2)**: min / max on one axis are transferred through
  the ratio to the other; the intrinsic (min- / max-content) inline size of
  a box with a ratio and a definite height is that height times the ratio.
- **Absolutely positioned (M3)**, **flex items (M4)**, **grid items (M5)**:
  the ratio where those algorithms size an `auto` axis from the other one.

## Milestones

| # | What | Files | Check | Status |
|---|---|---|---|---|
| **E119-M1** | Plan; `auto && <ratio>` (a replaced element's natural ratio first; the content box whatever `box-sizing`), a bare ratio sizes the `box-sizing` box; a block's height from any used width (an `auto` one too) and definite for its children; the automatic content-based minimum height, and minimum width when the width comes from a definite (also percentage) height, capped by `max-width`. | `style/src/{computed,properties,serialize}.rs`, `layout/src/{block,inline}.rs` | `css_css-sizing` reftest 182 → 214 / 288, testharness 21 → 23 / 30, `css_css-position` testharness 56 → 58 / 60; every reftest and CSS testharness list no loss; `cargo test --workspace` 3,076 | ✅ |
| **E119-M2** | Min / max-height transferred through the ratio to an `auto` (or content-keyword) width, the box's own min / max-width winning; a definite height gives a ratio box its min- / max-content widths (`width: min-content` etc.) and its contribution to its container's; an `auto`-width ratio box contributes within its transferred min / max. | `layout/src/{block,intrinsic}.rs` | `css_css-sizing` reftest 214 → 238 / 288 (`block-aspect-ratio-*` and `intrinsic-size-*` all), `css_css-flexbox` reftest 467 → 469 / 517; every reftest and CSS testharness list no loss; `cargo test --workspace` 3,077 | ✅ |
| **E119-M3** | Absolutely positioned boxes: between `top` and `bottom` the height comes from the ratio (not the insets), a definite height gives the width (not `left` / `right`), the containing block height known before the width; `auto` margins of a block centre a width the ratio gives. | `layout/src/block.rs` | `css_css-sizing` reftest 238 → 242 / 288 (`abspos-*` all, `auto-margins-001`); every reftest and CSS testharness list no loss; `cargo test --workspace` 3,078 | ✅ |
| **E119-M4** | Flex items: the base size through the ratio from the item's own definite cross size (not only a stretched one; a percentage once the container is not being measured; a column item's `auto` width is fit-content), its min-content size no smaller than its content's; the content sizes within the min / max cross sizes transferred through the ratio (its flexed size is not); a column item's width from its flexed height; a flex container's height from its ratio is definite. A box's automatic minimum height is its own `min-height`, also in the probe that measures it for a flex / table. | `layout/src/{flex,block,cache}.rs` | `css_css-sizing` reftest 242 → 259 / 288 (`flex-aspect-ratio-*` all), `css_css-flexbox` reftest 469 → 470 / 517; every reftest and CSS testharness list no loss; `cargo test --workspace` 3,079 | ✅ |
| **E119-M5** | Grid items: with `justify-self: normal` an item with a ratio is sized as a block in the inline axis — its width from its own definite height or the height it is stretched to, else filling; a grid container's height from its ratio is definite. A row flex item with a ratio contributes the width the height it was given makes (an `inline-flex` holds a stretched square). | `layout/src/{grid,intrinsic}.rs` | `css_css-sizing` reftest 259 → 265 / 288 (`grid-aspect-ratio-*` but `-041`), `css_css-flexbox` reftest 470 → 479 / 517 (`aspect-ratio-intrinsic-size-*`); every reftest and CSS testharness list no loss; `cargo test --workspace` 3,080 | ✅ |
| **E119-M6** | Integration: every list against `tests/wpt/baseline/`; example; bench; HANDOFF. | docs | no loss | ⬜ |
