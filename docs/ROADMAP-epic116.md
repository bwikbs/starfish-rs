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
| **E116-M3** | css-ui left overs: `outline-style: auto` (kept, drawn solid) and no `hidden`, a negative `outline-width` rejected, `0` written `0px`; `appearance: textfield` (no search chrome); `text-overflow` on every overflowing line, the clipped fragments kept for geometry (`LayoutBox::ellipsis_hidden`) and the ellipsis in the block's style; a transition is running at its start; a missing 0% / 100% keyframe is the underlying value; system colours (`Canvas`) apply; a translucent `accent-color` over Canvas; an outlined inline box gets fragments. | `style/src/{properties,serialize,grammar,lib}.rs`, `js/src/dom/{style,computed}.rs`, `layout/src/{inline,boxtree}.rs`, `paint/src/display.rs` | reftest 521 → 531 / 538, testharness 26 → 33 / 33, `text-overflow` reftests 11 → 17 / 46; `css_css-ui` 500 / 500 and 32 / 32; `css_css-{animations,transitions,color,overflow}` no loss; `cargo test --workspace` 3,063 | ✅ |
| **E116-M4** | Integration: the lists against `tests/wpt/baseline/`; example; bench; HANDOFF. | docs | no loss | ⬜ |
