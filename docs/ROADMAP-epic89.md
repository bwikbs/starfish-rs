# Roadmap — Epic 89: intrinsic sizing, vertical-align, presentational hints

What rendering real HTTPS sites after Epic 88 showed (Hacker News,
rust-lang.org, Wikipedia):

- **Nothing shrinks to fit.** A float, an inline-block, an absolutely
  positioned box, a flex item with `flex-basis: auto` and a table cell holding
  only blocks all take the full available width: the layout has no
  min-content / max-content measure (grid alone approximates one). Two short
  floats stack instead of sitting side by side; `ul { display: flex;
  flex-wrap: wrap }` puts every `li` on its own line; Hacker News' vote-arrow
  cell eats the table so every story title is pushed off-screen.
- **Flex / grid items are not blockified.** Inline children (`<a>`, `<span>`)
  of a flex container merge into one anonymous item instead of becoming one
  item each (CSS Display 3 §2.7), so a flex nav of links is one item.
- **No `vertical-align`** at all: `<sup>` / `<sub>` sit on the baseline,
  `img { vertical-align: middle }` does nothing, and table cells are always
  top-aligned (the UA default is `middle`).
- **No HTML presentational hints**: `bgcolor`, `align`, `valign`, `width` /
  `height` on table parts, `<font color>` … are ignored — Hacker News loses its
  orange bar and beige page, right-aligned ranks, top-aligned cells.

Found and fixed while planning (own commits): `@media (min-width: 30em)` never
matched (em / rem lengths in media features, 260e54d); every `overflow:
hidden` box composited a full-page layer, quadratic in the number of clipped
boxes — Hacker News 553 → 39 ms per frame (f92b4aa).

## Interface (E89-M1, in tree)

- `crates/layout/src/intrinsic.rs`:
  `content_widths(b, styled, doc, m, images, cache) -> ContentWidths { min, max }`
  — the min-content / max-content width of `b`'s **content box** (padding,
  border and margins excluded; add them yourself). It lays `b` out twice on a
  fresh containing block (very wide, then width 0) and reads the result back
  alignment-independently, memoized per element for the layout pass. It
  **leaves `b` laid out at a probe width**: lay it out again at the used width.
  `ContentWidths::fit(avail)` = `min(max(min, avail), max)` (CSS 2.1
  §10.3.5). Do not call it for a box whose width is definite — use that width.
  A box laid out inside the probe that shrinks to fit (a nested float,
  inline-block, flex item) is measured by its own content, so the probe is
  consistent once M2–M4 land.
- `starfish_style::VerticalAlign { Baseline, Sub, Super, TextTop, TextBottom,
  Middle, Top, Bottom, Length(Length) }` and `ComputedStyle.vertical_align`
  (not inherited; percentages are of the box's own `line-height`). UA:
  `sub` / `sup` → `sub` / `super`; `thead, tbody, tfoot, tr` → `middle`;
  `td, th` → `inherit`.
- `MeasureKind::{MaxContent, MinContent}` in `cache.rs`.
- The `#[allow(dead_code)]` on `mod intrinsic` / `MeasureKind` goes at M7.

Planned for concurrent implementation. Each milestone owns its files; put new
tests in a `#[cfg(test)] mod e89_tests` at the end of the file you own (not
`layout/src/lib.rs`), so the merges do not collide. **Do not edit
`intrinsic.rs`**: if it measures your case wrongly, work around it locally
and say so in your report.

| Milestone | Scope | Files | Done-when | Status |
|-----------|-------|-------|-----------|--------|
| **E89-M1** | **Plan** (this file) + the interface above. | docs, `layout` (intrinsic.rs, cache.rs), `style` | `content_widths` and `vertical_align` tested | ✅ |
| **E89-M2** | **Shrink-to-fit** (CSS 2.1 §10.3.5, §10.3.7, §10.3.9): a float, an inline-block and an absolutely / fixed positioned box whose `width` is `auto` (and, for abs-pos, not both `left` and `right` set) get `fit(available)` where available = containing width − the box's own margins, border, padding (abs-pos: − the insets that are set); then `min-width` / `max-width` clamp; percentage / px widths unchanged. The ruby inline-block special case (E56-M1) goes if the general rule covers it (its tests keep passing). | `layout` (block.rs, float.rs) | two `float:left` text boxes sit side by side, each as wide as its text; an inline-block holding a `<div>` hugs it; `position:absolute; right:0` box hugs its text at the right edge; a float with a long paragraph still fills the line (tested); `demo.html` PNG byte-identical | ✅ |
| **E89-M3** | **Flex items**: (a) blockification — every in-flow child element of a flex / grid container is its own item (inline → block, inline-block / inline-flex / inline-grid / inline-table → their block forms, replaced elements as themselves); only contiguous text runs are wrapped in an anonymous item (CSS Display 3 §2.7, Flexbox §4); (b) `flex-basis: auto` with no main size → the max-content width (row) via `content_widths`; (c) the automatic minimum size (Flexbox §4.5): a row item with `min-width: auto` and `overflow: visible` does not shrink below its min-content width (or its definite `width` if smaller). | `layout` (flex.rs, boxtree.rs `flexify_children` only) | `<ul style="display:flex;flex-wrap:wrap">` of short `li`s is one row of text-wide items; `justify-content: space-between` with two short items puts them at the edges at their natural widths; `<nav style="display:flex"><a>…</a> <a>…</a></nav>` has two items; an item never shrinks below its longest word (tested); `demo.html` PNG byte-identical | ✅ |
| **E89-M4** | **Table cells**: (a) a cell's min / max content width from `content_widths` (a cell holding only a 10 px block is 10 px + padding, an empty cell 0 — not the available width), replacing `max_content_right` and its full-width fallback; (b) automatic table layout with per-column min / max widths (CSS 2.1 §17.5.2.2, as browsers do: every column gets its min, the rest is shared towards the max widths; a table with a specified width distributes the extra); (c) cell `vertical-align`: `top` / `middle` / `bottom` place the cell's content within its row's height (`baseline` and the others act as `top` — shortcut). | `layout` (table.rs) | the Hacker News row structure (rank cell; a vote cell holding `<center><a><div style="width:10px;height:10px">`; the title cell; a following row whose first cell is `colspan=2` and empty) shows the title column at the right x (tested); `td{vertical-align:middle}` content centred in a taller row (tested); `/tmp/claude-1000/s/516009643522/scratchpad/hn/local.html` shows every story title; `demo.html` PNG byte-identical | ✅ |
| **E89-M5** | **HTML presentational hints** (HTML §15.3): author-level declarations with zero specificity, before every author rule (an author rule or inline style wins). At least: `bgcolor` (body, table, thead/tbody/tfoot, tr, td, th) → `background-color`; `text` (body) → `color`; `width` (table, td, th, col, hr) and `height` (table, tr, td, th) → `width` / `height` (number → px, `N%` → percent); `align` on table (`center` → auto margins; `left` / `right` → float) and on td/th/tr/thead/tbody/tfoot/div/p/h1–h6/caption → `text-align`; `valign` (td, th, tr, thead, tbody, tfoot) → `vertical-align`; `nowrap` (td, th) → `white-space: nowrap`; `<table border=N>` → table border N px outset + cells 1 px inset; `cellspacing` → `border-spacing`; `cellpadding` → padding of the table's cells; `<font color face size>`. The cascade cache must stay correct: an element's hints depend on its attributes (and a cell's on its table's `cellpadding` / `border`). | `style` (cascade.rs, a new `hints.rs`, lib.rs tests) | computed styles of HN-like markup (`<table bgcolor=#f6f6ef width=85%>`, `<td bgcolor=#ff6600>`, `<td align=right valign=top>`, `<font color=#828282>`, `cellpadding=4`) (tested); an author rule overrides a hint (tested); the cascade-cache tests pass; `demo.html` PNG byte-identical | ✅ |
| **E89-M6** | **`vertical-align` in line layout** (CSS 2.1 §10.8.1): inline boxes and atomic inlines (inline-block, img, svg, form controls) aligned by their computed `vertical_align`: `sub` / `super` lower / raise the baseline (as browsers: ≈0.2 em / ≈0.34 em of the parent's font size), `text-top` / `text-bottom` to the parent's content area, `middle` puts the box's midpoint at the parent baseline + half its x-height (≈0.25 em), a length / percentage raises by that amount, `top` / `bottom` align to the line box after the rest; the line box grows to contain every aligned box. | `layout` (inline.rs) | `<sup>` raised and `<sub>` lowered (tested by fragment y); `img{vertical-align:middle}` centred on the text's x-height; a `vertical-align:top` box aligned with the line top; a raised box makes the line taller (tested); `demo.html` PNG byte-identical | ✅ |
| **E89-M7** | **Integration**: Hacker News and rust-lang.org (local copies) side by side with the previous render; example page; `docs/BENCH.md` re-measured (no page slower); drop the `dead_code` allows; replace `table.rs`'s `width` attribute fallback by the M5 hint if equivalent. | `cli`, docs | covered by the milestone tests; `render` PNG byte-identical | ✅ |

## Found and fixed during M7

- **`intrinsic::content_widths` lazy-clone probe & `replaced_block`**: probing a live `LayoutBox` at width 0 left stale per-word `LineBox`es that lost inter-word spaces and `InlineBox` edges on relayout; `content_widths` now probes a lazy clone on cache miss, and `content_extent` returns `b.dimensions.content.width` for `replaced_block` elements.
- **`block::layout_block_children` float containing block**: `place_float`, `clear`, and `flow-root` float enclosure were passing `containing` (the parent's parent) instead of `d` (the container's own content area), placing floats at `x = 0` inside centered `body { margin: 24px auto; max-width: 640px }`.
- **`docs/examples/e89.html`**: changed `<p>An <span class="chip"><div>...` to `<div>` so the HTML5 parser does not auto-close `<p>` before `<div>`.
- **Cleanup**: removed `#[allow(dead_code)]` on `mod intrinsic` and `MeasureKind`, dropped unused `MeasureKind::TableCellWidth`, updated `measure_cache_dedupes_multipass` to 27 (9 cells × 3 keys: `MaxContent` + `MinContent` + `TableCellHeight`). Kept `table.rs`'s `width` attribute fallback because it also accepts `<td width="200px">` and `<colgroup width="...">`.

## Non-goals (deferred)

- Fixed table layout changes, `table-layout` beyond what exists, column
  `<col width>` beyond the hint.
- `vertical-align` baseline alignment of table cells (acts as `top`).
- `fit-content()` / `min-content` / `max-content` as `width` values.
- Grid intrinsic track sizing changes (grid keeps its own measure).
- Hints beyond the list above (`hspace`, `vspace`, `background=` urls,
  `<body link vlink alink>`, `<hr noshade size>`).
