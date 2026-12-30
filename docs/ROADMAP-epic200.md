# Roadmap — Epic 200: computed values given back

`getComputedStyle` told the initial value of every property that the engine does not use (`overscroll-behavior`,
`color-scheme`, `scroll-snap-type` …), and `none` for a gradient. A page that reads back what it set was misled.

| Milestone | What | Where | ✅ |
|---|---|---|---|
| **E200-M1** | The declared value of a property the engine has no field for is kept and given back as a computed one: lengths in px, colours as `rgb()`, inherited or not, cleared by its shorthand. The same for images that are not a `url()`, and for alignment with `safe`, `last baseline` and so on. `@supports` answers as before. | `crates/style/src/kept.rs` | ✅ |
| **E200-M2** | From the values of the engine: `mask-*`, `border-image-*`, `clip`, `font-variation-settings`, `font-feature-settings`, `grid-gap` and its longhands. | `longhand` in `crates/style/src/serialize.rs` | ✅ |
| **E200-M3** | What that showed to be wrong: `white-space-collapse` was not read, and `white-space` and `text-wrap-mode` did not know each other; `sign()` of a length is a number; a `calc()` below 0 is 0 in `gap`, `flex-basis`, `line-height` and `tab-size`; `inherit` and `initial` on one `mask-*` longhand did nothing; `border-image-width` took no `calc()` of percentages, and `border-image-*` did not animate. | `properties.rs`, `calc.rs`, `animate.rs` | ✅ |
| **E200-M4** | Specified values: `first baseline` is `baseline`, `left legacy` is `legacy left`, the numbers of `counter-*`, `mask-size: 1px` is `1px auto`. | `normalize_value` in `crates/js/src/dom/style.rs` | ✅ |

WPT: 25,011 of 26,718 → 25,091 of 26,792, no regressions: 74 testharness tests that were switched off are on again, and
six more pass.

## Not done

- `resize` still computes to `none`: there is no handle to resize with. (`resize-interactive.html` passes for that reason
  only, it asks no more than that nothing is resized.)
- `white-space-collapse: preserve-spaces` and `discard`.
- `calc(1 / 0)` as a whole value is invalid; it should be the biggest value.
- Font values are not brought into their canonical form when specified (`oblique 0deg`, the order of `font-variant-*`).
- `cross-fade()` and `image-set()` are given back as they were declared, not simplified.
