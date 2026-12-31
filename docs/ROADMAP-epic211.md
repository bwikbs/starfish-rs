# Roadmap — Epic 211: lines of text

| Milestone | What | Where | ✅ |
|---|---|---|---|
| **E211-M1** | A glyph whose outline is one box as wide as its cell (Ahem, the em dash, block elements) covers whole rows of pixels, so there is no soft edge at a baseline between two pixels. The golden image has the em dash of the demo page anew. | `bar` in `paint/src/glyph.rs` | ✅ |
| **E211-M2** | `text-align-last`, `justify-all` and `match-parent`. The last line, and one that ends in a forced break, has an alignment of its own; one that is justified and has no gap is in the middle. | `match_parent` in `style/src/cascade.rs`; `inline.rs` | ✅ |
| **E211-M3** | A line breaks after a zero width space, not before it. Glue (U+202F, U+2060, U+2011, …) holds text to an image or inline block beside it; U+00A0 does not. | `glues`, `word_break` | ✅ |
| **E211-M4** | `white-space: break-spaces`: each space takes room, may end a line, and stays with the word before it. | `collect_segment` | ✅ |
| **E211-M5** | The other spaces (U+1680, U+2000–U+200A, U+202F, U+205F, U+3000) hang at the end of a line as preserved ones do: they do not wrap, move aligned text or add to the size of the box. Before a forced break preserved spaces hang only as far as they do not fit. | `other_space`, `hangs`, `space_units` | ✅ |
| **E211-M6** | `<wbr>` (it did nothing before) and `</br>`. Tab stops go by the spaces of the block, from the start of its content, and are half a character away or more. `white-space` of an inline box lets the lines of a `nowrap` block wrap there. | `boxtree.rs`, `tree_builder.rs`, the tab in `break_lines` | ✅ |
| **E211-M7** | `text-wrap: balance` balances each paragraph (what a forced break ends), also beside floats and with `text-indent`. | `search_min_width` | ✅ |
| **E211-M8** | `overflow-wrap` breaks a word only if no line can hold it with all it is stuck to, and then also where an inline box starts or ends. No break inside of marks, emoji sequences and conjuncts (`clusters`). `word-break: keep-all` gives way when a word fits on no line. `hanging` and `each-line` of `text-indent`. `hyphenate-character`. Breaks after Tibetan and Ethiopic marks. | `loose`, `clusters`, `indent_of`, `hyphen_of` | ✅ |
| **E211-M9** | A line feed between two wide characters (but Hangul), or beside a zero width space, leaves no space. | `break_goes` in `boxtree.rs` | ✅ |

WPT: 27,244 of 28,904 → 27,647 of 29,293. 389 tests are on that were switched off (358 reftests, 31 of scripts), 14 that failed
pass, none that passed fails.

## Not done

- `hyphens: auto` needs the hyphenation patterns of a language; it still does what `manual` does.
- Words of Thai, Lao, Khmer and Myanmar are not looked up in a dictionary: a line may break between any two letters.
  So `word-break: manual` and `auto-phrase` do nothing.
- `text-justify: inter-character` and `distribute`; no-break spaces and the word separators of old scripts do not stretch.
- `white-space-collapse: discard` and `preserve-spaces`, `white-space-trim`.
- `text-wrap: balance` with `line-clamp` balances nothing if the clamp cuts lines off.
- A line feed at the edge of an element (`文<b>` line feed `文</b>`) still leaves a space: only one text node is looked at.
- `<textarea>` breaks its lines by rules of its own, which know no `break-spaces`.
- `unicode-bidi: plaintext` and `dir=auto` align each paragraph of a `<pre>` by the direction of the first one.
- `letter-spacing` is all behind a letter, as in browsers, not half on each side (CSS Text 4).
