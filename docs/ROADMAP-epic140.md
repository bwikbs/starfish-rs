# Roadmap — Epic 140: inline text — fullwidth punctuation, breaks in words

Runs beside Epics 139 to 144. Fullwidth punctuation always took a whole em,
because trimming it needs the measurer and the painter to agree on each
character. A word broke at a soft hyphen in the middle of a line at best, and
never after a hyphen. Part of the failures were not of text at all.

## Where it stands

The failing tests of `css/css-text` and `css/css-inline` at the baseline: 112
reftests and 25 testharness tests. 82 reftests and 19 testharness tests pass
now; one reftest is lost (see Left).

| Cause | Tests | Count |
|---|---|---|
| the runner left the variant of a test off its reference (M1), `text-spacing-trim` was unknown (M2), nested selector lists lost their parent (M3), a vertical block without a height broke after every character (M4) | `text-spacing-trim-*` | 65 |
| the variant of the reference (M1) | `dominant-baseline-auto?class=vertical-rl*` | 3 |
| no break after a hyphen, nor at a soft hyphen that starts a line or is beside an inline box (M5) | `hyphens-*` | 7 |
| no break in Thai (M5) | `word-break-normal-002`, `-003`, `-th-001` | 3 |
| `break-word` made the min-content width smaller (M6) | `overflow-wrap-min-content-size-004`, `-006`, `-008` | 3 |
| justified lines moved tab stops (M7) | `text-align-justify-tabs-001` | 1 |
| break classes of single characters (M5) | `i18n/*baspglwj*`, `*-pr-*`, `*-po-loose` | 14 (testharness) |
| spacing in percent, `word-wrap` (M8) | `letter-spacing-*valid`, `word-spacing-valid`, `word-wrap-*` | 5 (testharness) |

Among about 1,000 other reftests whose pages have such text or vertical lines, 6
more pass (`line-breaking-024` to `-026` and three of vertical text), and one
more is lost.

## Design

- **M1** (`cli/src/wpt/reftest.rs`): WPT's manifest gives a reference the
  variant of its test (`?class=vrl`); so does the runner now.
- **M2**: a trimmed mark is a text fragment of its own with
  `LayoutBox::half`. `ComputedStyle::run_features(half)` is the one place that
  says how such a fragment is shaped (`halt`, `vhal`): the breaker measures with
  it, the painter draws with it, and a font without the feature trims nothing.
  `trim_adjacent` (`layout/src/inline.rs`) runs once after the items of a block
  are collected, and only does something when there is a fullwidth mark; it cuts
  the marks that are half width beside their neighbour out of their words. What
  depends on the line is done when a word is placed: `halve` cuts the mark that
  starts the line or the one that ends it. `Mark::of` has the classes of CSS
  Text 4 §8.6.3, by the language. `font-variant-east-asian` came with it, as its
  widths (and the font features for them) turn the trimming off.
- **M3** (`css/src/parser.rs`): `.a { b, i {} }` was read as `.a b, i`.
- **M4**: such a block wraps at the height of its containing block, or not at
  all. An atomic inline takes its height of a vertical line, not its width.
- **M5**: `word_pieces` gives the pieces of a word lines may break between. It
  is asked only for a word that does not fit or has a soft hyphen, so other
  words are shaped whole, as before.
- **M6**: `LayoutCache::at_min` says that a min-content width is measured. It is
  part of the key of every measurement kept (`LayoutCache::keyed`), as it changes
  how high a box is.

## Milestones

| # | What | Files | Check | Status |
|---|---|---|---|---|
| **E140-M1** | A reference takes the variant of its test. | `cli/src/wpt/reftest.rs` | `dominant-baseline-auto` | ✅ |
| **E140-M2** | `text-spacing-trim`; `font-variant-east-asian`. | `layout/src/inline.rs`, `style/src/{computed,properties,serialize}.rs`, `paint/src/{display,selection}.rs` | `text-spacing-trim-*` | ✅ |
| **E140-M3** | Nested rules with selector lists. | `css/src/parser.rs` | `text-spacing-trim-span-001`, `-quote-001` | ✅ |
| **E140-M4** | Lines of a vertical block without a height. | `layout/src/inline.rs` | `text-spacing-trim-*?class=*vrl` | ✅ |
| **E140-M5** | Breaks after hyphens, at soft hyphens, in Thai, Lao, Myanmar, Khmer. | `layout/src/inline.rs` | `hyphens-*`, `i18n/*` | ✅ |
| **E140-M6** | `overflow-wrap: break-word` at min-content. | `layout/src/{inline,intrinsic,cache}.rs` | `overflow-wrap-min-content-size-*` | ✅ |
| **E140-M7** | Tabs in justified lines. | `layout/src/inline.rs` | `text-align-justify-tabs-001` | ✅ |
| **E140-M8** | Percentages in `letter-spacing`, `word-spacing`; `word-wrap` computed. | `style/src/{properties,grammar,serialize}.rs`, `js/src/dom/style.rs` | `parsing/*` | ✅ |
| **E140-M9** | Integration. | docs | `docs/WPT.md`, Epic 140–142, 144 | ✅ |

## Left

- Lost: `word-break-normal-ja-004` wants a line 5px too narrow for its text to
  break; now the full stop at its end is set half width and the text fits, as
  `text-spacing-trim: normal` says. `css-writing-modes/available-size-011`
  passed because every word was a column; it needs `max-height` as the room of a
  vertical block.
- `text-spacing-trim-trim-all-001` (4): the test does not set the property it is
  about, so it can not match its reference.
- `text-spacing-trim`: the class of a colon, dot or quote is by the language, not
  by where the font draws it; `break-all` and words longer than a line do not
  trim at the ends of their lines; the values that name one position
  (`trim-end`, `space-adjacent`…) are not known.
- `alignment-baseline-vertical-rl-001` (9): an inline box in another writing mode
  than its parent has to become an inline-block, with a height of its own.
- `boundary-shaping-*` (5): text is shaped for each inline box apart.
- `text-align-*-last-default` (5): equal to their reference, which does not match
  its own reference.
- `word-break-normal-km-000` needs a dictionary; `overflow-wrap-cluster-*` and
  the vowel signs of Indic scripts need grapheme clusters.
- `hyphens-none-015`, `line-break-anywhere-overrides-uax-behavior-007`,
  `empty-span-size-002`, `text-box-trim-half-leading-block-box-005`: one cause
  each, not looked into.
- `text-wrap` keeps its mode and style in one field, so `nowrap balance` is lost
  (4 testharness tests); `〜` and `゠` start a line in any language (2).
- A vertical block without a height still ends with a height of 0.
