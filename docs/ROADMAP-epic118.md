# Roadmap — Epic 118: white space and line breaking

Runs after Epic 117. The `css_css-text` reftest list is the second largest
failing reftest list (338 / 607), and its biggest clusters are how lines
break: `white-space/` (83 fail), `line-break/` (42), `word-break/` (21),
`overflow-wrap/` (7). These are the behaviours every page with a code
block, a `<textarea>`, CJK text or a long URL depends on: preserved spaces
at the end and start of a line, `break-spaces`, `line-break: anywhere`,
`word-break: break-all`, and the control characters a page cannot see.

## Where it stands

Measured at `3e5d3785b` (after Epic 117), the 150 failing reftests of
those four directories:

| Group | Fail | What is wrong |
|---|---|---|
| `control-chars-07F`, `-08E` … `-09F` | 19 | a control character draws nothing (the face maps it to an empty glyph, or nothing has it) |
| `pre-wrap-*`, `pre-wrap-leading-spaces-*`, `textarea-pre-wrap-*`, `white-space-pre-wrap-trailing-spaces-*`, `trailing-space-and-text-alignment-*`, `pre-wrap-align-*` | ~40 | preserved spaces at the start of a line are no break opportunity; spaces at the end of a line do not hang (they wrap, or they move the alignment) |
| `break-spaces-*`, `*-ideographic-*`, `trailing-ideographic-space-*` | ~22 | `break-spaces` spaces hang instead of taking room and breaking after; U+3000 is not a space for breaking and hanging |
| `line-break-anywhere-*` | 26 | `line-break: anywhere` breaks only where `word-break: break-all` would |
| `word-break-break-all-*`, `break-boundary-*`, `word-break-normal-*` | 21 | `break-all` around punctuation and inline boxes, breaks between letters across element boundaries |
| `line-break-{loose,normal,strict}-*` | 14 | CJK line-break strictness (small kana, iteration marks, prolonged sound mark) |
| `overflow-wrap-*` | 7 | `overflow-wrap` with min-content and preserved spaces |

## Design

- **Control characters (M1)**: a Cc character other than tab, line feed,
  carriage return and form feed is shaped as U+FFFD (css-text-3 §4.1.1:
  "rendered as a visible glyph"), in the shaper, so layout and paint agree.
- **Preserved spaces at line edges (M2)**: in `pre-wrap` the spaces before
  a word at the start of a line end a line of their own when the word does
  not fit after them; spaces at the end of a line hang (they are placed but
  do not count for fitting or alignment; `pre-wrap` with `text-align: end`
  / `center` puts the text, not the spaces, at the edge).
- **`break-spaces` and other spaces (M3)**: `break-spaces` spaces take room
  and the line may break after each one; U+3000 and the other space
  separators hang at a line's end like a space in `pre-wrap`.
- **Breaking anywhere (M4)**: `line-break: anywhere` makes every typographic
  character unit a break opportunity, ahead of `word-break` and
  punctuation; `word-break: break-all` breaks letters and numbers, not
  before closing punctuation, across inline box boundaries.
- **CJK strictness (M5)**: the `line-break` table for small kana, iteration
  marks and U+30FC (strict forbids a break before them, normal / loose
  allow it).

## Milestones

| # | What | Files | Check | Status |
|---|---|---|---|---|
| **E118-M1** | Plan; a control character (Cc but tab, line feed, carriage return, form feed) is shaped as U+FFFD at its own cluster. | `paint/src/font.rs` | `control-chars-*` 44 → 63 / 63, `css_css-text` reftest 338 → 357 / 607; `css_css-text` testharness, `css_css-text-decor` no loss; `cargo test --workspace` 3,072 | ✅ |
| **E118-M2** | Preserved spaces at the start and end of lines: in `pre-wrap` spaces alone never wrap (they hang) and the spaces a line starts with end a line of their own when the word after them does not fit; `<textarea>` lines the same; `overflow-wrap: anywhere` breaks inside a word only when nothing else fits (it was as eager as `break-all`). | `layout/src/{inline,form}.rs` | the group 0 → 23 / 36 (+2 `overflow-wrap`), `css_css-text` reftest 357 → 382 / 607; `css_CSS2`, `html`, `css_css-ui`, `css_css-pseudo`, `css_css-text-decor` reftests and `css_css-text` testharness no loss; `cargo test --workspace` 3,073 | ✅ |
| **E118-M3** | The ideographic space: no break before it, and at the end of a line it hangs (but with `break-spaces`); `break-all` splits a word not before what may not start a line; `line-break: anywhere` (from M4: its tests passed by chance before and failed with the first change) splits every character. | `layout/src/inline.rs` | the `break-spaces` / ideographic group 0 → 21 / 21, `line-break-anywhere-*` 23 more; `css_css-text` reftest 382 → 426 / 607; `css_CSS2`, `html`, `css_css-writing-modes`, `css_css-pseudo` reftests and `css_css-text` testharness no loss; `cargo test --workspace` 3,074 | ✅ |
| **E118-M4** | `word-break: break-all` of the inline box a word is in (not only the block's): not before closing punctuation, `.`, `/`, `!`, `?`, U+1361 nor after opening punctuation and prefixes, never around a no-break space (UAX #14 CL / CP / IS / EX / SY / OP / PR / GL), the same between words; not inside a `white-space: pre` / `nowrap` box; preserved spaces a line starts with take room before the split. Found: a space alone in an inline box (`a<span> </span>b`) was dropped as if between blocks. | `layout/src/{inline,boxtree}.rs` | `word-break-*` +16; every reftest list no loss (`css_css-ruby` +1); every testharness and testdriver list no loss (`css_css-text` 81 → 97 / 122, `dom_events` +1) | ✅ |
| **E118-M5** | CJK `line-break` per inline box: `strict` alone keeps small kana, `ー`, `〜`, `゠` from starting a line (it was every value); `normal` keeps `･`, `％`, `￠` with what they follow and `＄`, `￡`, `￥` with what follows; `loose` lets postfixes (`℃`, `％`, `°`, `‰`, `′`) start and prefixes (`€`, `№`, `＄`) end a line and breaks between `‥` / `…`. Committed with M4. | `layout/src/inline.rs` | `line-break-{loose,normal,strict}-*` 28 / 28; `css_css-text` reftest 426 → 459 / 607 with M4; `cargo test --workspace` 3,076 | ✅ |
| **E118-M6** | Integration: every list against `tests/wpt/baseline/`; example (`docs/examples/e118.html`); bench; HANDOFF. | docs | every list no loss, 4 better; bench as before but `line-break: normal` CJK (+5 %, more break points) | ✅ |

## Results (M6)

- `css_css-text` reftest **338 → 459 / 607**, testharness 81 → 97 / 122
  (the `line-break` `-cpm-` / `-po-` tests of every language); every group
  the epic took on: `control-chars` 63 / 63, `break-spaces` 21 / 21,
  `line-break-{loose,normal,strict}` 28 / 28, `line-break-anywhere` 29 / 30,
  `word-break` 38 / 42, `pre-wrap` 33 / 37, `overflow-wrap` 14 / 19.
- Every crashtest, testharness, testdriver and reftest list run: no loss;
  the 4 that changed (`css_css-text` ×2, `css_css-ruby` 28 → 29, `dom_events`
  51 → 52) are copied into `tests/wpt/baseline/`. `cargo test --workspace`
  3,076; clippy clean; golden byte-identical; the examples the same as
  before but `e118.html` (new) and `e86.html` (a random UUID);
  `STARFISH_CHECK_INCREMENTAL=1` clean on every example; window smoke.
- Bench (`docs/BENCH.md`): pre-wrap code and `break-all` URLs as before or
  faster; 30,000 characters of `line-break: normal` Japanese +5 % (small
  kana and `ー` may start a line now: more units to place), the same text
  `strict` as before.

### Found and fixed during the epic

- **A space alone in an inline box was dropped** (`foo<span> </span>bar`
  read `foobar`): white-space-only text was taken for text between blocks
  unless the box before it was inline (`boxtree.rs`).
- **`overflow-wrap: anywhere` was as eager as `break-all`**: it split words
  that would have fit on the next line (M2).
- **Small kana and `ー` never started a line**, whatever `line-break`:
  CSS Text 3 keeps them from it under `strict` only (M5).

### Left

- Thai, Khmer and Lao words (`word-break-normal-th` / `-km`, `-002`, `-003`:
  a dictionary breaker); Ethiopic word spacing beyond `break-all`.
- `pre-wrap` with `text-align: justify` (`white-space-pre-wrap-justify-002`)
  and RTL punctuation (`pre-wrap-align-*-002`); a float next to preserved
  spaces (`pre-wrap-float-001`); the background of a span's hanging spaces
  (`white-space-pre-wrap-trailing-spaces-021`); `pre-wrap-020` (Ahem glyphs
  on a fractional baseline are antialiased, not snapped).
- `<textarea>` ignores `white-space` and `text-align`
  (`trailing-space-and-text-alignment-*`).
- `overflow-wrap` of a cluster and in min-content sizes; `line-break:
  anywhere` with `white-space: pre-wrap` hanging spaces
  (`line-break-anywhere-and-white-space-004`); the UAX #14 rules beyond the
  classes this epic needed.
