# Roadmap — Epic 224: line breaks by the Unicode classes

Where a line may break between two characters without a space (CSS Text 3 §5) came from short lists of characters picked by hand. It comes from the line break classes of Unicode now (UAX #14), so that the punctuation of all scripts counts.

| Milestone | What | Where | ✅ |
|---|---|---|---|
| **E224-M1** | One function says if a line may break between two texts: by the classes of the characters (`icu_properties`, which was in the build for host names), for words, for the units of Chinese and Japanese text, between elements and for `break-all` and `keep-all`. Brackets of all scripts do not end or start a line; a line may end after the word dividers and dandas of historic and Indic scripts. | `layout/src/breaks.rs`; `rules_of`, `cjk_units`, `word_pieces`, `break_opportunities` of `inline.rs` | ✅ |
| **E224-M2** | `line-break` by the language: what `loose` lets start or end a line (centered punctuation, postfixes, prefixes), and `〜` and `゠`, in Chinese and Japanese only, which the script of the language tag can say too (`en-Hrkt`). `strict` keeps the halfwidth small kana from the start of a line; `loose` takes all leaders apart. | `breaks.rs` (`tailored`, `Rules::cjk`) | ✅ |

WPT: 30,239 of 31,830 → 30,411 of 32,000 (170 tests of `css-text/i18n` switched on).

## Not done

- Within words of ASCII (`a/b?c`, `f(x)`, `a|b`) a line ends after a hyphen only, as in browsers; `css3-text-line-break-baspglwj-026` wants one after `|`.
- `css-text-line-break-{ja,zh}-pr-{normal,strict}`: they want no break between an ideograph and a prefix such as `€`; UAX #14 allows it (LB 31), only not after the prefix (LB 23a).
- Thai, Lao, Khmer and Myanmar break after syllables, not words: that needs a dictionary.
- Three rules of UAX #14 that look further than the two characters and their neighbour: pairs of regional indicators, numbers with brackets (LB 25), and quotation marks after spaces.
