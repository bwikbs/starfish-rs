# Roadmap — Epic 113: CSS value grammars for `el.style`

Runs after Epic 112. The E108-M6 backlog item "a value grammar per property"
(`docs/design/E108-M6.md`, "Left as they are"): `declaration_valid` asks
whether a value changes the computed style, so a value of the right shape
that the engine ignores (`justify-items: auto`, a `url()` modifier, a third
`box-shadow` color) is taken, and one equal to the initial value
(`column-gap: normal`) is refused. The largest `*-invalid` / `*-valid`
parsing clusters of the CSS lists, re-measured after Epic 112.

## Where it stands

| Cluster | List | Failing subtests (before) |
|---|---|---|
| `url()` modifiers (`cross-origin()`, `integrity()`, `referrer-policy()`, duplicates, unquoted) and a bare string as an image | `css_css-values` | `url-request-modifiers-invalid` 38 |
| Alignment keywords out of their grammar | `css_css-align` | `parse-justify-items-004` 32 |
| `box-shadow` shapes (two colors, split length runs, a negative blur, `%`) | `css_css-backgrounds` | `box-shadow-invalid` 23 |
| Gaps (`normal`, negative, three values; `0` written `0px`) | `css_css-align` | `*gap-*` 36 |
| Keyword lists and shapes: `color-scheme`, `mask-composite`, `white-space-collapse`, `text-wrap`, animation / transition times and counts, `text-shadow`, `flex`, `transform-origin`, the gradient `at <position>` | various | ~110 |

## Milestones

| # | What | Where | Check | Status |
|---|---|---|---|---|
| **E113-M1** | `style/src/grammar.rs`: `check(prop, value)` decides before the probe for alignment (`align-*` / `justify-*`), `box-shadow`, gaps, the image properties (no bare string), `url()` modifiers anywhere. A value with a math function `math_types` cannot read is left to the probe. | `style/src/{grammar,properties}.rs`, `js/src/dom/style.rs` (gap `0` → `0px`) | `grammars_reject_what_the_cascade_would_ignore`; `url-request-modifiers-invalid` 38/38, `parse-justify-items-004` 32/32, `box-shadow-invalid` 40/40, the gap tests all pass | ✅ |
| **E113-M2** | More grammars: `color-scheme`, `mask-composite`, `white-space-collapse`, `text-wrap`, `animation-duration` / `-delay` / `-iteration-count`, `transition-duration` / `-delay`, `text-shadow`, `flex`, `transform-origin`, the `at <position>` of radial / conic gradients. Canonical forms: `color-scheme` puts `only` last, `text-wrap` drops its defaults, `text-shadow` is written color first, `flex` expands with the basis first too (`0` → `0px`). | same, `style/src/shorthands.rs` | same test; the `*-invalid` tests of these properties all pass, `color-scheme-valid` 22/22, `text-wrap-valid` 22/22, `text-shadow-valid` 10/10, `flex-valid` 14/16 | ✅ |
| **E113-M3** | Integration: the CSS lists, `web-animations_api`, `html_basic` against the baseline; HANDOFF. | docs | `css_css-align` 195 → 268, `css_css-masking` 37 → 87, `css_css-text` 588 → 812, `css_css-backgrounds` 213 → 265, `css_css-animations` 29 → 45, `css_css-color-adjust_dev_basic` 0 → 16, `css_css-transforms` 43 → 53, `css_css-transitions` 53 → 63, `css_css-images` 25 → 34, `css_css-text-decor` 24 → 31, `css_css-flexbox` 196 → 202; no new loss in the 57 CSS lists, `web-animations_api`, `html_basic` (the one `minmax-length-computed` rounding loss is E109-M3's) | ✅ |

Left: the serialization of a math function with `sign()` (`flex-valid`, two
subtests); computed `justify-items` keeps the engine's coarse keywords
(`start` reads `flex-start`; `parse-justify-items-001` / `-003`, not in the
lists).

**Epic 113 complete.**
