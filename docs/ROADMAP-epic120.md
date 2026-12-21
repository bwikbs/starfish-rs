# Roadmap — Epic 120: counters and generated content

Runs after Epic 119. `css_CSS2` is the largest failing reftest list (2,686 /
2,936), and its second cluster is `generated-content/` (34 fail): the
counter styles a `counter()` / `counters()` names, the scope of a counter a
`::before` resets, `\A` and `white-space` in generated text, `attr()` and
quote keywords mixed with strings. The same gaps fail 9 tests of
`css_css-counter-styles` and 12 of `css_css-lists`, and they show on pages
that number their headings or sections with counters.

## Where it stands

Measured at `c8566bdd8` (after Epic 119):

| Group | Fail | What is wrong |
|---|---|---|
| `content-006` … `-035`, `content-counter-002` … `-010` | ~25 | `counter(c, disc)` and the other symbol styles (`circle`, `square`) and `armenian` / `georgian` fall back to decimal; `counters()` of a counter the `::before` itself resets |
| `css-counter-styles/armenian`, `/georgian` | 8 | `list-style-type: armenian` / `georgian` (and `upper-` / `lower-armenian`) |
| `content-172`, `content-white-space-003` / `-004`, `multiple-content-values-001`, `content-056` | 5 | `\A` with `white-space`, quote keywords between strings, `attr(cite)` |
| `counters-hidden-001`, `counters-root-000`, `content-counter-016`, `css-lists/counter-*`, `counters-005` | ~8 | counters on `display: none` / `contents` elements and on the root, an invalid `counter()` |
| `css-lists/nested-marker*`, `marker-quotes`, `marker-dynamic-content-change` | 4 | `::marker` content |

## Design

- **Counter styles (M1)**: the predefined styles of CSS Counter Styles 3
  §6–7 a page names: `disc`, `circle`, `square`, `disclosure-open` /
  `-closed` (cyclic), `armenian` / `upper-armenian` / `lower-armenian`,
  `georgian` (additive), `cjk-decimal`, `hebrew`, `hiragana`, `katakana`
  and the iroha / earthly-branch / heavenly-stem ones, in `counter()`,
  `counters()` and `list-style-type` alike, each with its range and its
  fallback to `decimal`.
- **Counter scope (M2)**: a `counter-reset` on a `::before` / `::after`
  makes a new counter for it (CSS Lists 3 §4.5), and `counters()` reads the
  whole nesting; counters skip `display: none`, and `display: contents`
  elements take part.
- **Generated text (M3)**: `\A` is a line feed that `white-space` keeps or
  collapses; quote keywords mix with strings; `attr()` of any attribute.

## Milestones

| # | What | Files | Check | Status |
|---|---|---|---|---|
| **E120-M1** | Plan; the predefined counter styles. | `style/src/counters.rs`, `layout/src/boxtree.rs` | `content-*`, `css3-counter-styles-*` | ✅ |
| **E120-M2** | Counter scope: pseudo-elements, `display: none` / `contents`, the root. | `style/src/counters.rs` | `content-021` …, `counters-*` | ✅ |
| **E120-M3** | Generated text: `white-space` (a `\A` too) and a `nowrap` inline in a wrapping block, quotes among strings, an invalid `counter()`. | `style/src/properties.rs`, `layout` | `content-white-space-*`, `multiple-content-values-001` | ✅ |
| **E120-M4** | Integration: every list against `tests/wpt/baseline/`; example; bench; HANDOFF. | docs | no loss | ⬜ |
