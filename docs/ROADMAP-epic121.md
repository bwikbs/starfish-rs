# Roadmap — Epic 121: conditional rules and stylesheet syntax

Runs after Epic 120. After generated content, the next CSS clusters that a
page meets on its first lines are the conditional rules and the syntax
around them: `css_css-conditional` passes 41 of 75 reftests, `CSS2/syntax/`
fails 39, `css_css-variables` 27. A stylesheet that wraps rules in
`@supports (display: grid)` inside `@media`, or that has one malformed
at-rule, lost rules that follow it.

## Where it stands

Measured at `82683434e` (after Epic 120):

| Group | Fail | What is wrong |
|---|---|---|
| `at-supports-*` with `(margin: 0)` | 20 | a declaration whose value is the initial one reads as unsupported |
| `at-supports-002` / `-003` / `-023`, `css-supports-025` / `-026` / `-046` | 6 | `@media` and `@supports` inside one another are skipped |
| `at-supports-021` / `-024` / `-031` / `-033` / `-038` / `-039` | 6 | an at-rule ended by `;` takes the next rule's block; a `;` in a condition |
| `at-media-002`, `at-media-whitespace-optional-001` | 2 | `@media not all`, `@media unknown`, `@media{` |
| `CSS2/syntax/` | 39 | escapes, `@charset`, the encoding of a stylesheet, bad at-rules and blocks |
| `css_css-variables` | 27 | `var()` edges |

## Design

- **`@supports` (M1)** judges a declaration as `CSS.supports` does
  (`declaration_valid`: the value changes the initial or a perturbed
  style, or the grammar check says so), not only by whether it differs
  from the initial style.
- **Nesting (M2)**: a `@media` / `@supports` block inside another carries
  the conditions of those around it (`gates`); the cascade emits its rules
  when every one matches. An at-rule whose prelude ends at a `;` is a
  statement: it is dropped there.
- **Syntax (M3)**: the CSS 2 syntax tests by group, after a look at each.

## Milestones

| # | What | Files | Check | Status |
|---|---|---|---|---|
| **E121-M1** | Plan; `@supports` judges a declaration as `CSS.supports`. | `style/src/properties.rs` | `at-supports-*` | ✅ |
| **E121-M2** | `@media` / `@supports` nested; at-rule statements; `@media` edge preludes. | `css/src/parser.rs`, `css/src/model.rs`, `style/src/lib.rs` | `css_css-conditional` | ✅ |
| **E121-M3** | Stylesheet syntax: component values in error recovery, `!` that is not `!important`, ID selectors, string line continuations, `@-1x`, url escapes, legacy `rgb()` mixing, an invalid `background`. | `css/src`, `style/src/properties.rs` | `CSS2/syntax/` | ✅ |
| **E121-M4** | Integration: every list against `tests/wpt/baseline/`; example; bench; HANDOFF. | docs | no loss | ✅ |

## Results (M4)

- `css_css-conditional` reftest **41 → 75 / 75**; `css_CSS2` 2,727 →
  2,741 / 2,936 (`syntax/` 142 → 155 / 181); `css_css-variables`,
  `css_css-fonts` +1; `css_css-syntax` testharness +1 (2 subtests);
  `2dcontext` +2.
- Every crashtest, testharness, testdriver and reftest list run: no loss;
  the 6 that changed are copied into `tests/wpt/baseline/`. `cargo test
  --workspace` 3,085; clippy clean; golden byte-identical; the examples the
  same as before but `e121.html` (new) and `e86.html` (a random UUID);
  `STARFISH_CHECK_INCREMENTAL=1` clean on every example; window smoke.
- Bench (`docs/BENCH.md`): a page of 3,000 conditional rules as fast as
  before although they now apply.

### Found and fixed during the epic

- **`@supports` read a declaration with an initial value as unsupported**
  (`margin: 0`, `color: black`…) (M1).
- **`@media` / `@supports` inside one another were skipped** (M2).
- **An at-rule ended by `;` took the next rule's block** as its own, and
  a `;` or `{` inside `[ ]` ended an unknown at-rule (M2, M3).
- **A stray `!` was ignored**: `color: red ! bad` applied (M3).
- **`@supports` parsed a stylesheet each time a page restyled** once it
  asked `declaration_valid`: now remembered (M4).

### Left

- `@charset` and the encoding of a stylesheet (`at-charset-*`,
  `character-encoding-031` … `-037`): 21 tests.
- A `url(` whose text holds `/*` or `{` (`uri-012`, `uri-016`), a bad
  string (an unescaped newline), `blocks-001`, `declarations-009`,
  `escapes-001`.
- The background shorthand checks words, not where lengths and functions
  stand.
