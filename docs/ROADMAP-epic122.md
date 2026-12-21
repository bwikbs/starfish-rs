# Roadmap — Epic 122: box property values

Runs after Epic 121. The values of the box properties — sizes, margins,
paddings, insets, border widths, colors and styles, and their logical
(`-block-` / `-inline-`) forms — are what scripts read and write most
through `el.style` and `getComputedStyle`. `css_css-logical` fails 29
testharness files on them, `css_css-box` 8, `css_css-backgrounds` 14:
`width: -10px` is taken, `padding-block: 10px 10px` serializes as two
values, `calc(10px - 0.5em)` gives a negative border, a `%` padding
resolves against the viewport.

## Where it stands

Measured at `104072b6b` (after Epic 121):

| Group | Fail | What is wrong |
|---|---|---|
| `*-invalid` (sizes, padding, border widths, colors, margin / inset shorthands) | ~25 | a negative size or padding, a unitless border width, `auto` or a comma in a color, 3 values in a two-value shorthand are taken |
| `*-valid` | ~10 | `10px 10px` is not shortened to `10px`, `0` is not `0px`, `#234` is not `rgb(34, 51, 68)` |
| `*-computed` | ~15 | a negative `calc()` is not clamped to 0; a `%` margin or padding resolves against the wrong box; `float` / `clear: inline-start` |

## Design

- **Grammar (M1)**: `grammar::check` gains the box properties: the
  non-negative `<length-percentage>` ones and their keywords, border widths
  (`<length [0,∞]> | thin | medium | thick`), colors (one `<color>` each),
  and the arity of the shorthands (1–4 physical, 1–2 logical).
- **Serialization (M2)**: a shorthand drops the values its last ones repeat;
  a zero length is `0px`.
- **Computed values (M3)**: a non-negative property clamps its `calc()` at
  0; a `%` margin / padding resolves against the containing block's inline
  size; `float` / `clear` keep `inline-start` / `inline-end`.

## Milestones

| # | What | Files | Check | Status |
|---|---|---|---|---|
| **E122-M1** | Plan; the grammar of the box properties. | `style/src/grammar.rs` | `*-invalid` | ✅ |
| **E122-M2** | Serialization of their specified values. | `style`, `js/src/dom/style.rs` | `*-valid` | ✅ |
| **E122-M3** | Their computed values. | `style`, `js` | `*-computed` | ✅ |
| **E122-M4** | Integration: every list against `tests/wpt/baseline/`; example; bench; HANDOFF. | docs | no loss | ✅ |

## Results (M4)

Every list against `tests/wpt/baseline/` (2026-12-22): no loss.
`css_css-logical` 21 → 50 / 51 (subtests 423 → 477), `css_css-backgrounds`
22 → 31 / 36, `css_css-box` 21 → 26 / 29, `css_css-values` 20 → 21 / 32,
`css_css-will-change` 9 → 10 / 12 reftests, `css_CSS2` 2,741 → 2,742. Bench
the same (`docs/BENCH.md`); golden unchanged; example `docs/examples/e122.html`.

## Found and fixed during the epic

- `will-change: transform` made no containing block, so a `%` padding of an
  absolutely positioned box resolved against the viewport.
- A first M1 took any function (`round()`, `random()`, `compute()`) as a
  box value: `calc-invalid-parsing`, `random-invalid` and `at-supports-018`
  regressed. Such a value is left to the probe again.

## Left

- `float` / `clear: inline-start | inline-end` (4 subtests): the box tree
  needs them mapped by `direction`.
- A negative `calc(% - px)` padding is clamped only in `getComputedStyle`,
  not in layout (`shortcut:` in `serialize.rs`).
- `border-image-*` computed values, `border-radius` with `/` serialization,
  `background-*` list grammar beyond attachment and origin.
