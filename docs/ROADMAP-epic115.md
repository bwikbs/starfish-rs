# Roadmap — Epic 115: first letter, first line and quotes

Runs after Epic 114. The largest failing reftest cluster of the default
build was `css/CSS2/selectors` (427 / 509 failing): 405 of them are
`first-letter-punctuation-NNN`, one test per punctuation character —
`::first-letter` took the first `char` only (E35-M3 MVP), never the
punctuation around the letter. The epic takes `::first-letter` to the spec,
adds `::first-line` (the parser dropped its rules) and the language-aware
marks of `quotes: auto`.

## Where it stands

Measured at `747ef5e7d` (after Epic 114) on a list of the 625 reftests of
`css/CSS2/selectors/`, `css/css-pseudo/` and every other test named
`first-letter` / `first-line` (built from the URLs in
`tests/wpt/baseline/reftest/`): **158 / 625**.

## Design

- **First letter (M1, M2)**: `boxtree.rs` `first_letter_span` finds the
  span in a run as Chrome's `FirstLetterLength`: white space, then Ps / Pe /
  Pi / Pf / Po punctuation, one letter with its marks, then punctuation;
  punctuation that ends a run is the first letter alone
  (`first-letter-with-span`). The span is an inline box (a block when the
  pseudo floats) holding a run, so its background, border, padding and
  float apply. The walk looks into inline boxes and in-flow blocks; it
  skips markers and out-of-flow boxes, and stops at an atomic inline, a
  `<br>` or an inner element's own first letter. Only block containers
  (block, inline-block, flow-root, table cell, caption) have one.
- **First line (M3)**: parse `::first-line`; cascade it per host like
  `::first-letter`; cascade each element on the host's first line again
  under it; inline layout breaks the lines with those styles to find the
  first line, then keeps them for the items on it.
- **Quotes (M4)**: `quotes: auto` gives the marks of the element's language
  (CLDR delimiters), and the UA sheet uses `auto`.

## Milestones

| # | What | Files | Check | Status |
|---|---|---|---|---|
| **E115-M1** | Plan; the first-letter span with punctuation. | `layout/src/boxtree.rs`, `layout/Cargo.toml` (`unicode-properties`, already built for rustybuzz) | the list 158 → 567 / 625 | ✅ |
| **E115-M2** | The first-letter box and where it applies: box around the run (float, background), block descent, atomic inline / `<br>` stop, block containers only, nested first letters; decode its background images. | `layout/src/boxtree.rs`, `paint/src/lib.rs` | the list → 577 / 625, no loss; `cargo test --workspace` 3,053 | ✅ |
| **E115-M3** | `::first-line`: parsed; cascaded per host; `StyledTree::derive_first_lines` cascades each element on the host's first line (inlines, and the first in-flow block down) again with its parent's first-line style as the parent, into `first_line_of` (what `pseudo(id, FirstLine)` returns); the box holding the first line is marked (`LayoutBox::first_line`); `layout_inline` breaks the lines once with every item in its first-line style to find what fits on the first line, and keeps those items in it (`Generated { FirstLine }`). | `css/src/{parser,selector}.rs`, `style/src/{lib,cascade,memory,restyle_mutation}.rs`, `layout/src/{boxtree,inline}.rs`, `paint/src/paint_only.rs`, `js/src/dom/computed.rs` | the list → 595 / 625, no loss; `cargo test --workspace` 3,055 | ✅ |
| **E115-M4** | `quotes: auto` by language: the UA sheet leaves `quotes` `auto`; `auto` takes the marks of the parent's language (`counters::auto_quotes`, CLDR rows for the WPT languages and common ones). | `style/src/{counters,cascade,matching,ua}.rs` | the 35 reftests named `quote`: 5 → 23, no loss (`quotes-0NN`, `quotes-first-letter-002/005`, `first-letter-with-quote`, `first-letter-quote-001`) | ✅ |
| **E115-M5** | Integration: the list, 32 lists against `tests/wpt/baseline/`; example `docs/examples/e115.html`; bench; HANDOFF. The fixes below. | `layout/src/inline.rs`, `paint/src/selection.rs`, `style/src/lib.rs`, docs | no loss; `cargo test --workspace` 3,056 | ✅ |

## Results (M5)

- The list of 625: **158 → 595**. `css_CSS2` reftest 2,261 → 2,686 / 2,936,
  `css_css-content` 6 → 22 / 23, `css_css-pseudo` 66 → 77 / 96,
  `css_css-grid` 161 → 163 / 222 (`grid-first-letter-003`,
  `grid-container-ignores-first-letter-002`); the quote reftests 5 → 23 / 35.
- 32 lists run (reftest, testharness, crashtest, testdriver of CSS2,
  css-pseudo / -content / -display / -grid / -text / -fonts / -inline /
  -lists / -ruby / -backgrounds / -contain, selectors, html, mathml, editing):
  no loss against `tests/wpt/baseline/`. `cargo test --workspace` 3,056;
  clippy clean; golden and the stable examples byte-identical;
  `STARFISH_CHECK_INCREMENTAL=1` clean on every example; window smoke.
- Bench (`docs/BENCH.md`): pages without the pseudo-elements unchanged; 500
  paragraphs with `::first-line` and `::first-letter` render 45 → 53 ms
  (the second line-breaking pass and the derived styles).

### Found and fixed during M5

- **The first line took a word more than its styles fit** (the example: a
  bold 17 px first line, then the next word at 15 px pulled up after it).
  The second pass breaks with the block's own styles after the first line;
  it now ends the first line before the item the first pass ended it at
  (`end_first`, not at a forced break), and the wrapped line starts without
  the space before its first word.
- **Selection and hit testing skipped first-line text**: its runs are
  `Generated { FirstLine }`, which `selection::frags` dropped (a double
  click on a first line selected nothing). They map to the element's text
  in its first-line style (shell test
  `a_double_click_on_a_first_line_selects_its_word`).
- **Every restyle re-derived every first line** (1.3 ms a mutation on the
  500-paragraph page, 0.1 before): `derive_first_lines` takes the restyled
  nodes and redoes only the hosts with one around or in them (0.2 ms).
- The first-line probe pass ran over the whole block: it stops when the
  first line is known.

### Left

- The items of the first line are found by breaking it once in its styles;
  a word split across the end (hyphenation, `break-all`) and the strut
  (the block's, not the first line's) are not handled.
- First-line styles are cascaded without container queries, `@scope`,
  shadow-tree rules and animations (`derive_first_lines`).

## Not in this epic

- A first letter's inherited properties come from the originating element,
  not from the inline (or `::before`, or `display: contents` element) the
  letter is in (`before-first-letter-selector-001`,
  `display-contents-first-letter-002`).
- Punctuation in one text node and the letter in the next
  (`first-letter-quote-004` / `-005`).
- `::highlight`, `::selection`, `::marker` reftests in `css/css-pseudo/`.
