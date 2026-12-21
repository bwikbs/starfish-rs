# Roadmap — Epic 116: widget appearance

Runs after Epic 115. `css/css-ui/compute-kind-widget-generated` is the
largest failing reftest group of `css_css-ui` (132 / 440 failing): every
test of `<meter>`, `<progress>` and the list box `<select>`. A test sets
one property on the widget from script, to the value it already has; the
reference is the widget with `appearance: none`. CSS UI 4 says an author
value for a background or border property (the "appearance-disabling
properties") makes such a widget lose its native look, as if
`appearance: none`. The engine kept the native look, and with
`appearance: none` it drew `<meter>` / `<progress>` as nothing and the list
box without its options.

## Where it stands

Measured at `b59a0e118` (after Epic 115) on every test of `css/css-ui/`,
`html/rendering/widgets/` and every reftest named `appearance` in
`tests/wpt/lists/` (reftest 538, testharness 33, testdriver 8, crashtest 8),
plus the 362 tests of `compute-kind-widget-generated` outside the lists
(`<input type=search / color>`, `<textarea>`, inputs, grouped):

| List | Before |
|---|---|
| reftest (lists) | 388 / 538 |
| reftest (the rest of `compute-kind-widget-generated`) | 220 / 362 |
| testharness | 26 / 33 |
| testdriver | 6 / 8 |

## Design

- **Fallback (M1)**: the cascade notes when the winning declaration of an
  appearance-disabling property (`background*`, `border*` but
  `border-collapse` / `border-spacing`) is an author one and not `revert`
  (`ComputedStyle::appearance_fallback`, not inherited, computed
  `appearance` unchanged). Paint takes the used appearance `none` for a
  widget with it, but for a checkbox, radio or range (their references are
  native: Chrome keeps them) and a drop-down select (it becomes
  `menulist-button`, which looks as `auto`); `appearance: menulist-button`
  keeps the look. An author `revert` now takes the UA origin's value (it was
  `unset`): the style of the UA declarations alone is computed for an
  element that has one, and the property copied from it.
- **Primitive appearance (M2)**: `appearance: none` (or fallback) draws
  what Chrome's shadow parts draw: `<progress>` a grey bar with a green
  value, `<meter>` its gradient bar with the optimum / sub-optimum /
  even-less-good gradient of its value (`low`, `high`, `optimum`, also for
  the native look); a `<select>` keeps its text (the selected option, or the
  list box rows) without the arrow.
- **css-ui left overs (M3)**: what of the remaining `css/css-ui` failures is
  small (outline parsing, `text-overflow`, transparent `accent-color`,
  `appearance` animation).

## Milestones

| # | What | Files | Check | Status |
|---|---|---|---|---|
| **E116-M1** | Plan; `appearance_fallback` from the cascade (repaint damage); paint's used appearance; `revert` to the UA origin. | `style/src/{cascade,computed}.rs`, `paint/src/display.rs` | reftest 388 → 521 / 538, the rest of the directory 220 → 362 / 362, `css_css-cascade` testharness 7 → 9, no loss; `cargo test --workspace` 3,058 | ✅ |
| **E116-M2** | Primitive appearance of meter, progress, select (text kept, no arrow); meter regions (`layout::meter_region`), yellow / red also for the native look. | `paint/src/display.rs`, `layout/src/{form,lib}.rs` | the lists unchanged (both sides of a test draw the same), no loss; `cargo test --workspace` 3,060 | ✅ |
| **E116-M3** | css-ui left overs: `outline-style: auto` (kept, drawn solid) and no `hidden`, a negative `outline-width` rejected (a math one clamps), `0` written `0px`; `appearance: textfield` (no search chrome); `text-overflow` on every overflowing line, the clipped fragments kept for geometry (`LayoutBox::ellipsis_hidden`) and the ellipsis in the block's style; a transition is running at its start; a missing 0% / 100% keyframe is the underlying value; system colours (`Canvas`) apply; a translucent `accent-color` over Canvas; an outlined inline box gets fragments. | `style/src/{properties,serialize,grammar,lib}.rs`, `js/src/dom/{style,computed}.rs`, `layout/src/{inline,boxtree}.rs`, `paint/src/display.rs` | reftest 521 → 531 / 538, testharness 26 → 33 / 33, `text-overflow` reftests 11 → 17 / 46; `css_css-ui` 500 / 500 and 32 / 32; `css_css-{animations,transitions,color,overflow}` no loss; `cargo test --workspace` 3,063 | ✅ |
| **E116-M4** | Integration: 49 lists against `tests/wpt/baseline/`; `docs/examples/e116.html`; bench; the incremental check compares the frame's band only. | docs, `paint/src/{paint_only,incremental,lib}.rs` | no loss (one subtest, below); `cargo test --workspace` 3,063 | ✅ |

## Results (M4)

- The compute-kind reftests of the plan: **388 → 531 / 538**, the rest of
  the directory 220 → 362 / 362, its testharness 26 → 33 / 33. `css_css-ui`
  reftest 358 → 500 / 500, testharness 25 → 32 / 32; `html` reftest 380 →
  383 / 471; `css_css-cascade` testharness 7 → 9 / 9; `css_css-animations`
  10 → 13 / 19, `css_css-transitions` 7 → 9 / 21 and reftest 2 → 3 / 3;
  `css_css-text` testharness 68 → 81 / 122; `css_css-color` reftest 113 →
  115 / 139.
- 49 lists run (reftest, testharness, testdriver, crashtest of css-ui,
  html, forms, cascade, animations / transitions / web-animations, color,
  overflow, text, text-decor, backgrounds, values, variables, pseudo,
  inline, writing-modes, borders, selectors, CSS2): no loss but one
  subtest that the binary before the epic fails too (below); the 13 that
  changed are copied into `tests/wpt/baseline/`. `cargo test --workspace`
  3,063; clippy clean; golden byte-identical; the examples the same as
  before but `e116.html` (new) and `e86.html` (a random UUID);
  `STARFISH_CHECK_INCREMENTAL=1` clean on every example; window smoke.
- Bench (`docs/BENCH.md`): 400 rows of form controls the same; a 1,500-line
  `text-overflow` block renders 156–164 → 138–144 ms (the clipped text is
  no longer painted).

### Found and fixed during M4

- **`STARFISH_CHECK_INCREMENTAL` failed on a page taller than its band**
  (the generated `text-overflow` page, and the same page without it; the
  binary before the epic too): a command crossing the band's edge is drawn
  past it by a full raster but not by a patch of the dirty rows. Those rows
  are not the frame's: the check compares the band only
  (`incremental::same_pixels_in`).

### Left

- `minmax-length-computed.html` › `max(1mm, 2mm)`: `7.55905px` against
  `7.55906px`, an f32 rounding the binary before the epic has too (the
  baseline file is older).
- Fails in the plan's lists: `option-checked-styling`,
  `option-empty-label*` (option rendering), `select-appearance-sizing-in-flex`
  (customizable select), the vertical radio baselines
  (`radio-appearance-native-vertical-*`); 29 of the 46 `text-overflow`
  reftests (scrolling with an ellipsis, `text-overflow` strings, bidi).
- A focus ring (`outline-style: auto`) is drawn as a solid outline.
