# Roadmap — Epic 88: CJK line breaking, inline backgrounds, fonts

What Epic 87's integration showed on real pages: a Chinese / Japanese
sentence never wraps (lines only break at spaces), so example.com's Chinese
line overflows its body; inline elements paint no background, border or
padding (`<mark>`, `<span style="background:…">`, inline badges); italic text
is upright unless an italic face exists (no synthetic oblique); a block-level
replaced element (`svg { display: block; margin: auto }`, a centred `<img>`)
is laid out as inline content, so auto margins do nothing; and any page with
CJK text costs ≈0.5 s and ≈350 MB per CJK face because fontdue parses every
glyph of a Noto CJK face up front, again for every page.

Planned for concurrent implementation: no shared interface is needed (M1 is
this plan). M2 (`layout/inline.rs`: word splitting / break opportunities),
M3 (`layout/inline.rs`: the inline-box branch of item collection + line
boxes, and `paint/display.rs`), M4 (`paint/font.rs`, `paint/raster.rs`) and
M5 (`layout/boxtree.rs`, `layout/block.rs`) run in parallel — M2 and M3 both
edit inline.rs, in different functions, and keep their edits local; M6
integrates.

| Milestone | Scope | Crates | Done-when | Status |
|-----------|-------|--------|-----------|--------|
| **E88-M1** | **Plan** (this file). | docs | — | ✅ |
| **E88-M2** | **CJK line breaking**: a break opportunity between two CJK characters (ideographs, kana, Hangul syllables, fullwidth forms) and between CJK and non-CJK text, as UAX #14 does for `word-break: normal`; no break before closing punctuation / small kana / prolonged sound mark (`、。，．」』）〕】》〉！？ー` …) or after opening punctuation (`「『（〔【《〈` …); `word-break: keep-all` keeps CJK runs together (Korean words), `break-all` unchanged. Justification and `text-align` keep working. | `layout` (inline.rs) | a Chinese sentence wraps inside a narrow box; `。` never starts a line; `keep-all` Korean wraps only at spaces (tested); `demo.html` PNG byte-identical | ✅ |
| **E88-M3** | **Inline box decorations**: an inline element's `background`, `border` and `padding` are painted around its fragments on every line it spans (CSS 2.1 §10.8 / §9.4.2: horizontal padding + border + margin take space at its first / last fragment; vertical padding and border do not change the line height); `box-decoration-break: slice` only. | `layout` (inline.rs, collection + line boxes), `paint` (display.rs) | `<mark>` and `<span style="background:#ff0;padding:0 4px;border:1px solid">` across a line break paint per line (tested); `demo.html` PNG byte-identical | ✅ |
| **E88-M4** | **Fonts**: (a) synthetic oblique — when italic / oblique is requested and the chosen face is upright, shear the glyph (≈14°, as browsers do); (b) large faces (system fallback, `@font-face`) no longer cost a full parse: glyph outlines are read and rasterised on demand (e.g. `ttf-parser` outlines filled with `tiny-skia`, both already dependencies) for faces above a size threshold, so a page with one CJK line stays well under 100 MB and 0.15 s in release. Vendored faces keep their current rasteriser (golden byte-identical). | `paint` (font.rs, raster.rs) | `<i>` in DejaVu Sans is slanted (tested by glyph bitmap shear); release `render` of a page with a CJK line: time and peak memory measured before / after in the commit message; golden byte-identical |✅ |
| **E88-M5** | **Block-level replaced elements**: `img`, `svg`, `canvas`, `video`, `iframe`/`embed` with `display: block` (or `flex`/`grid` items, already blocks) are laid out as block boxes in normal flow: their used width / height as today, auto margins centre them, vertical margins (incl. negative) apply, no anonymous line box around them. | `layout` (boxtree.rs, block.rs) | `<img style="display:block;margin:auto">` and `svg{display:block;margin:-2.75em auto 0}` centred with the margin applied (tested); `demo.html` PNG byte-identical | ✅ |
| **E88-M6** | **Integration**: example.com (local copy) wraps its Chinese line and centres its icon; example page; `docs/BENCH.md` CJK row. | `cli`, docs | covered by the milestone tests; `render` PNG byte-identical | ✅ |

Found and fixed during M6:

- `insertAdjacentHTML` / `innerHTML` lost a leading `<style>` (parsed into
  the fragment's head); `document.head` was missing; anonymous blocks did
  not inherit `text-align` & co. (commit ffc2e4d).
- E88-M4 asked fontdb for a face's bytes on every glyph and text run to
  know whether it is "large" — a file read for system faces — costing
  ≈20% per frame on `demo.html` (0.77 → 0.93 ms user CPU per frame); the
  answer is now kept per face.

Known limit: an inline element's start / end edge is a separate line item,
so a line can break between it and the space before it (a badge at a line
start keeps a small gap).

## Non-goals (deferred)

- Full UAX #14 (all classes, `line-break: strict/loose`), hyphenation,
  `word-break: auto-phrase`.
- `box-decoration-break: clone`, inline `outline`, `border-radius` on inline
  fragments.
- Sharing one `FontDb` between pages, `font-synthesis` control, synthetic
  bold changes.
