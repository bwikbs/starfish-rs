# Epic 134 — Inline text: case, alignment, decoration, spacing

The failures left in `css/css-text/white-space`, `css/css-text/text-transform`,
`css/CSS2/text` and `css/css-text-decor` looked like single tests, but half of
them have seven causes: `text-transform` without titlecase and language, form
controls that ignore `text-align`, decoration lines in the wrong size, emphasis
marks and underlines in the wrong place, `text-indent` and `word-spacing` with
one case missing, `text-wrap: balance` that drops the alignment, and two gaps
in the HTML parser.

## Where it stands

Measured before the work, at 8866dd1ae: 59 tests of these directories fail.

| Cause | Tests | Count |
|---|---|---|
| `text-transform`: titlecase, first letter of a word, Turkish and Azeri | `text-transform-bicameral-005`, `-006`, `text-transform-cap-002`, `-003`, `text-transform-capitalize-007`, `-016`, `-031`, `text-transform-upperlower-040`…`-043` | 11 |
| Text of a form control is always at the left | `trailing-space-and-text-alignment-001`, `-002`, `-003`, `-005`, `-rtl-001`, `-rtl-003`, `-rtl-005` | 7 |
| Decoration lines: `calc()` with a percentage, thickness, one dotted pattern per element | `text-decoration-thickness-calc`, `text-underline-offset-calc`, `text-decoration-subelements-004`, `text-decoration-thickness-length-rounding-002`, `text-decoration-dotted-002` | 5 |
| Emphasis marks on punctuation; `auto` positions do not know the language | `text-emphasis-punctuation-1`, `text-emphasis-position-auto-001`, `-002`, `text-underline-position-auto-001` | 4 |
| `text-indent` in `rtl`, `word-spacing` on a no-break space | `text-indent-rtl-001`, `word-spacing-remove-space-002`, `-005` | 3 |
| `text-wrap: balance` aligns in the narrow width | `text-wrap-balance-align-001` | 1 |
| The parser keeps the line break after `<pre>`, does not know `&Tab;` | `white-space-zero-fontsize-001`, `white-space-nowrap-011` | 2 |

## Design

- **M1** (`layout/src/boxtree.rs`): `transform_node_text` transforms a DOM text
  node with the style and language of its parent; layout, `innerText` and the
  accessibility tree all call it. `capitalize` skips what is not a letter or a
  number at the start of a word, uses the titlecase (`ǆ` → `ǅ`, `ß` → `Ss`),
  and looks at the inline text before the node, so `T<span>his` has one
  capital. Turkish and Azeri have their own `i`. `language` in
  `style/src/matching.rs` also reads `xml:lang` (not yet for `:lang()`).
- **M2** (`paint/src/display.rs`): `control_line_x` says where a line of a text
  control starts, by `text-align` and `direction`. Paint, the selection
  highlight, the caret and a click use it. The trailing spaces of a
  `<textarea>` line hang. Text at the right stays off the arrows of a number
  or date field.
- **M3** (`style/src/computed.rs`, `properties.rs`, `layout/src/inline.rs`): a
  thickness or offset may be a `calc()` with a percentage. A thickness goes
  down to a whole pixel. Lines that reach a block are those of an inline box
  around its text, so an `auto` thickness comes from the block's font size. A
  dotted or dashed pattern goes on through inline boxes with the same
  decorating boxes.
- **M4** (`layout/src/boxtree.rs`, `style/src/cascade.rs`): marks skip
  punctuation but for the symbols the specification lists. `auto` is under for
  Chinese marks; the underline of vertical Japanese, Korean and Mongolian text
  is at the right. A style that depends on the language is not shared.
- **M5** (`layout/src/inline.rs`, `measure.rs`): the indent is at the right of
  an `rtl` line. `word-spacing` widens each word separator of CSS Text 3 §8.1.
- **M6** (`layout/src/inline.rs`): a balanced line is broken in the narrow
  width, but aligned in the whole one.
- **M7** (`html/src/tree_builder.rs`, `entities.rs`): one line break right
  after a `<pre>`, `<listing>` or `<textarea>` tag is dropped (HTML
  §13.2.6.4.7); `&Tab;` and `&NewLine;` are known.

## Milestones

| # | What | Files | Check | Status |
|---|---|---|---|---|
| **E134-M1** | Titlecase, words across nodes, Turkish and Azeri. | `boxtree.rs`, `matching.rs`, `a11y.rs`, `js/src/dom/members.rs` | `text-transform-*` | ✅ |
| **E134-M2** | `text-align` and `direction` in text controls. | `display.rs`, `textsel.rs`, `paint/src/lib.rs` | `trailing-space-and-text-alignment-*` | ✅ |
| **E134-M3** | Size and pattern of decoration lines. | `computed.rs`, `properties.rs`, `inline.rs` | `text-decoration-*`, `text-underline-offset-calc` | ✅ |
| **E134-M4** | Emphasis marks and `auto` positions by language. | `boxtree.rs`, `cascade.rs`, `display.rs` | `text-emphasis-*`, `text-underline-position-auto-001` | ✅ |
| **E134-M5** | `text-indent` in `rtl`; all word separators. | `inline.rs`, `measure.rs`, `font.rs` | `text-indent-*`, `word-spacing-*` | ✅ |
| **E134-M6** | Alignment of balanced lines. | `inline.rs` | `text-wrap-balance-align-001` | ✅ |
| **E134-M7** | Line break after `<pre>`; `&Tab;`, `&NewLine;`. | `html/src/tree_builder.rs`, `entities.rs` | `white-space-zero-fontsize-001`, `white-space-nowrap-011` | ✅ |
| **E134-M8** | Integration: every list against `tests/wpt/baseline/`; bench; HANDOFF. | docs | `docs/WPT.md`, Epic 133–138 | ✅ |

## Left

The causes below come from the tests and their images; only the first is
traced in the code.

- **Lost: `text-indent-rtl-002`.** It passed because two errors were equal: a
  negative indent moved text the wrong way in `rtl`, and a block with a fixed
  width stands at the left of an `rtl` containing block, where CSS 2.1 §10.3.3
  puts it at the right. The first is fixed (M5), so the test and its reference
  now differ. The second is block layout (`calculate_widths` does not know the
  direction of the container). `text-align-white-space-005` also needs a box
  at the right edge of an `rtl` container (an abs static position).
- The unit of bidi is a word: `bidi-flag-emoji`, `-02` (flags are split),
  `bidi-span-002`, `white-space-bidirectionality-001`,
  `white-space-collapsing-bidi-002` (which run a space belongs to),
  `pre-wrap-align-left-002`, `-end-002` (the full stop at the end of a word).
- Spaces at the end of a line: `line-edge-white-space-collapse-001` (a space
  before an empty inline box with a border), `trailing-ogham-003`,
  `text-decoration-skip-spaces-004` (`break-spaces`),
  `white-space-pre-wrap-trailing-spaces-021` (background of hanging spaces),
  `white-space-intrinsic-size-003`, `white-space-collapsing-breaks-001`
  (no break between a `nowrap` box and what follows).
- Glyphs are drawn at a fraction of a pixel, so the edge of a red reference
  shows: `text-indent-103`, `-104`, `pre-wrap-020`. Whole baselines change
  every page.
- `text-transform-upperlower-016` wants `ᾀ` → `ᾈ`; `uppercase` gives `ἈΙ`, the
  full mapping that CSS Text asks for. `-006` (a dot above `i`) and `-106`
  (Greek accents) differ in 10 pixels. Dutch `ij`, Greek and Lithuanian rules
  are not there.
- `text-decoration-inset-020`, `-021` (the property is not supported),
  `text-decoration-va-length-001` (an overline by the baseline of its box),
  `text-underline-offset-variable` (`from-font` needs the metrics of the
  font), `pre-wrap-float-001` (a word that does not fit beside a float),
  `white-space-pre-wrap-justify-002` (the space that is stretched among
  several preserved ones).
- `css/css-text/text-spacing-trim`: trims single characters; its own epic.

## Results (M8)

- `docs/WPT.md`, Epic 133–138: `css_css-text`, `css_css-text-decor`,
  `css_CSS2` reftests. `text-indent-rtl-002`, lost at M5, passes with Epic 133.

## Found and fixed during the integration

- `tr-Cyrl` is Turkish in another script: the rules of the dotless i are
  not for it.
