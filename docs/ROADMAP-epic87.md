# Roadmap — Epic 87: what real sites showed

Browsing real HTTPS sites (Epic 86) showed basic rendering gaps: Korean,
Japanese and Chinese text is drawn as boxes although Noto CJK fonts are
installed (the fallback chain only has the vendored faces); `max-width` with
`margin: auto` does not centre (example.com's body); whitespace-only text
between two inline elements is dropped (`<b>a</b> <i>b</i>` → "ab",
`collapse_ws(" ")` returns `""`); per-side borders (`border-top: 2px solid`,
`border-*-style`, `border-*-color`) are not implemented at all; `<code>` /
`<kbd>` are not monospace.

Planned for concurrent implementation: no shared interface is needed (M1 is
this plan); M2 (`style` + `paint/display.rs`), M3 (`paint/font.rs`,
`paint/shape.rs`) and M4 (`layout`) touch disjoint files and run in
parallel; M5 integrates.

| Milestone | Scope | Crates | Done-when | Status |
|-----------|-------|--------|-----------|--------|
| **E87-M1** | **Plan** (this file). | docs | — | ✅ |
| **E87-M2** | **Per-side borders**: `ComputedStyle` keeps a style and a colour per side; `border-{top,right,bottom,left}` shorthands, their `-style` / `-color` longhands, 1–4 values for `border-style` / `border-color`, `border-block` / `border-inline` (+ `-width/-style/-color`) as physical sides (horizontal-tb ltr); CSS-wide keywords for the new longhands; a side whose style is `none` / `hidden` has a used width of 0. Paint draws each side with its own colour and style. | `style`, `paint` (display.rs) | `border-top: 4px solid red` alone draws only a top edge; four colours draw four sides (tested); `demo.html` PNG byte-identical | ✅ |
| **E87-M3** | **System font fallback**: when no face of the fallback chain has a glyph, use an installed system face that has it — CJK families first (`Noto Sans CJK KR/JP/SC/TC`, `Noto Serif CJK …`, `NanumGothic`, `Droid Sans Fallback`, …), then any face, cached per character, deterministic; font collections (`.ttc`) with their face index. `FontDb::vendored_only()` is unchanged (golden tests stay byte-identical). | `paint` (font.rs, shape.rs) | `한국어 日本語 中文` shapes to real glyphs when a CJK font is installed (tested, skipped without one); golden unchanged | ✅ |
| **E87-M4** | **Layout**: whitespace-only text between inline-level siblings becomes one collapsible space (dropped next to blocks and at line edges, as today); a width clamped by `max-width` / `min-width` re-runs the auto-margin rules (CSS 2.1 §10.4), so `max-width: 26em; margin: auto` centres. | `layout` | `<span>a</span> <span>b</span>` has a gap; `max-width` + `margin: auto` / `margin: 0 auto` centred (tested) | ✅ |
| **E87-M5** | **Integration**: the common UA rendering defaults (HTML §15.3) — `code, kbd, samp, tt, pre` monospace, `pre` keeps whitespace, italic `i, em, cite, var, dfn, address`, underlined links (`a[href]`, not `:any-link`, which would turn the cascade cache off) / `u, ins`, struck `s, del`, `mark`, smaller `small, sub, sup`, `blockquote` / `dd` / `figure` indents, `hr`, `center`, `dt` block; example.com centred with its Chinese line drawn; example page. | `style` (ua.rs), docs | UA defaults tested; `render` PNG of `demo.html` byte-identical | ✅ |

Seen during M5, for later epics:

- CJK text has no line-break opportunities between ideographs (example.com's
  Chinese line overflows its 26em body).
- Inline boxes paint no background / border / padding (`mark`, badges).
- No synthetic oblique: `font-style: italic` is upright unless an italic
  face exists (DejaVu Sans has none vendored).
- A block-level replaced element (`svg { display: block; margin: auto }`)
  is not centred.
- A page with CJK text costs ≈0.5 s and ≈350 MB per CJK face (release):
  fontdue parses every glyph of a Noto CJK face up front, and every page
  builds its own `FontDb`.

## Non-goals (deferred)

- `lang`-aware CJK font choice (a Korean page drawn with the KR face), font
  fallback for `@font-face` families, emoji colour fonts.
- `border-radius` with differing side colours (corner joins), `groove` /
  `ridge` / `inset` / `outset` (still solid), vertical writing modes for
  logical borders.
- The monospace font-size quirk (`font-family: monospace` → 13px).
