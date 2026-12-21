# Roadmap — Epic 128: colour spaces

Runs after Epic 127. `color(a98-rgb …)`, `color(prophoto-rgb …)` and
`color(rec2020 …)` were linearized with the sRGB transfer curve (an E44
approximation), so sRGB `#008000` written in them came out `rgb(17, 127,
14)`, `rgb(0, 108, 0)` and `rgb(0, 115, 0)`. `color(display-p3-linear …)`
was not a colour. `lab()`/`lch()` lightness over 100 and
`oklab()`/`oklch()` over 1 drew lighter instead of clamping, though their
serialization clamped. `color-mix(in xyz | xyz-d50 | xyz-d65 |
srgb-linear, …)` was invalid. `css-color` passed 115 of 139 reftests at the
E127-M4 commit.

## Where it stands

| Group | Fail | What is wrong |
|---|---|---|
| `a98rgb-001`, `prophoto-rgb-001`, `rec2020-001` | 3 | the sRGB curve in place of the space's own |
| `display-p3-linear-001`…`-006` | 6 | the space is unknown |
| `lab-`, `lch-l-over-100-*`, `oklab-`, `oklch-l-over-1-*` | 8 | lightness not clamped when drawing |
| `color-mix-non-srgb-001` | 1 | no linear-light mixing space |
| `color-mix-currentcolor-*` | 3 | a mix with `currentColor` inherits as a colour, not as the mix |
| `currentcolor-001`, `system-color-hightlights-vs-getSelection-*` | 3 | other |

## Design

- **M1** (`css/src/color.rs`): each space linearizes with its own curve
  (CSS Color 4 §10): a98-rgb a 563/256 power, prophoto-rgb a 1.8 power with
  a linear toe below 1/32, rec2020 the BT.2020 curve; `display-p3-linear`
  is display-p3 without its curve. `lab_to_rgba` clamps L to [0, 100],
  `oklab_to_rgba` to [0, 1], which covers lch/oklch and relative colours.
- **M2**: `color-mix()` in `srgb-linear`, `xyz`, `xyz-d50`, `xyz-d65`.
  Each is a linear map of linear-light sRGB, so a premultiplied mix in any
  of them is the same colour: one `MixSpace::Linear`.

## Milestones

| # | What | Files | Check | Status |
|---|---|---|---|---|
| **E128-M1** | Plan; transfer curves, `display-p3-linear`, lightness clamp. | `color.rs` | `a98rgb-001`, `display-p3-linear-*`, `*-l-over-*` | ✅ |
| **E128-M2** | Linear-light mixing spaces. | `color.rs` | `color-mix-non-srgb-001` | ✅ |
| **E128-M3** | Integration: every list against `tests/wpt/baseline/`; example; bench; HANDOFF. | docs | no loss | ✅ |

## Results (M3)

Every list against `tests/wpt/baseline/` (2026-12-22): no loss.
`css-color` reftests 115 → 133 / 139. Bench the same (`docs/BENCH.md`);
golden unchanged; example `docs/examples/e128.html`.

## Found and fixed during the epic

- `display-p3` and the gradient / `color-mix()` path linearized inside
  `p3_to_linear_srgb`; the caller does it now, so `display-p3-linear`
  shares the matrix.

## Left

- `color-mix-currentcolor-*` (3): `color-mix(…, currentColor …)` computes
  to a colour, so a child inheriting it does not mix its own `color`.
- `color-mix()` and colours in general are 8-bit sRGB once computed: an
  out-of-gamut mix is clipped (`gradient-longer-hue-*` references).
- `currentcolor-001` (anti-aliased edges of bold text on its own colour),
  `system-color-hightlights-vs-getSelection-*`.
