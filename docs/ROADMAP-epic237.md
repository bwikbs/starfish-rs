# Epic 237: text, as CSS Text 3 and 4 have it

The tests of `css-text` that were switched off: 254 reftests and 45 testharness files.

## How

| | |
|---|---|
| M1 | `style/src/text_lines.rs` knows the grammar of the properties of the module, and what a script gets back. New: `hanging-punctuation` with all its values, `text-spacing`, `text-group-align`, `word-space-transform`, percentages in `letter-spacing` and `word-spacing`, `text-justify: inter-character`, `word-break: manual`, `text-transform: math-auto`. |
| M2 | `layout/src/transform.rs`: cases by language (`icu_casemap`), `full-width`, `full-size-kana`. `Selection.toString()` gives the transformed text. |
| M3 | `layout/src/autospace.rs`: `text-autospace` parts a word where the kinds of characters change; the part after it has a `gap`, which counts on a line that has something before it. All 2,231 named character references (`html/src/entities.rs`): there were 234. |
| M4 | `hanging-punctuation`: what may hang is left out when the line is filled (`may_hang`) and when it is aligned (`hang`). At the start it is a smaller indent. |
| M5 | `word-space-transform` turns `<wbr>` and U+200B into spaces after white space was collapsed (`autospace::separate`). |
| M6 | Letters of a cursive script join over the edges of elements and lines: a run has the letter before and after it (`RunForm::beside`), which the shaper gets as context. No `letter-spacing` within those scripts, after marks and after characters without a width. |
| M7 | A hyphen after a cursive letter does not change the form of that. A box out of flow after a soft hyphen does not hide it. |
| M8 | Between two elements a line breaks by the `white-space` of the nearest box both are in. A collapsed space still lets the line break. U+1680 goes away at the end of a line. |
| M9 | `justify_line` also widens what is beside ideographs, after U+00A0 and the other word separators, and with `inter-character` between all letters; `text-justify` is that of the element the gap is in. `text-group-align` moves the finished lines. |

WPT: 35,056 of 36,621 → 35,227 of 36,776.

## Not done

- `text-autospace` is `no-autospace` at first, as in browsers; the standard says `normal`. So the `initial` subtests fail.
- `auto-phrase` (`word-break`, `word-space-transform`) and words of Thai, Lao, Khmer and Myanmar: these need dictionaries. Lines there break after any syllable.
- `hyphens: auto` still does what `manual` does. So `hyphenate-limit-chars`, which is only about that, stays as it was: kept, without an effect.
- `text-fit` and `text-align-all`: no browser has them outside of experiments.
- Letters in two elements are no ligature (lam and alef in `shaping_lig-000`): each box is shaped on its own.
- `text-justify: inter-character` does not widen Hebrew and the cursive scripts.
- `text-group-align` looks at block boxes only, and not at floats.
- `word-space-transform-007` and `-009` want spaces to collapse that the standard, and their own text, say do not.
- The `*-pr-normal` and `*-pr-strict` tests of `i18n` want no line to begin with `±` or `€` in Chinese and Japanese; the standard leaves these to the browser.
- `css-ui/text-overflow-ruby` passed by accident: both it and its reference broke the line beside an `<input>`. The reference does not any more (`white-space: pre` around both sides); the base of a ruby still does.
- `LRE` and the like in `white-space-collapse-002` have a width here.
