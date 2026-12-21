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
| **E120-M4** | Integration: every list against `tests/wpt/baseline/`; example; bench; HANDOFF. | docs | no loss | ✅ |

## Results (M4)

- `css_CSS2` reftest **2,686 → 2,727 / 2,936** (`generated-content/` 131
  → 163 / 165); `css_css-counter-styles` 25 → 33 / 34; `css_css-lists` 31
  → 36 / 43; `css_css-contain` and `css_css-text` +1 each.
- Every crashtest, testharness, testdriver and reftest list run: no loss;
  the 5 that changed are copied into `tests/wpt/baseline/`. `cargo test
  --workspace` 3,083; clippy clean; golden byte-identical; the examples the
  same as before but `e120.html` (new) and `e86.html` (a random UUID);
  `STARFISH_CHECK_INCREMENTAL=1` clean on every example; window smoke.
- Bench (`docs/BENCH.md`): counters in nested lists the same; paragraphs
  with `nowrap` spans lay out again in 53 ms (was 89).

### Found and fixed during the epic

- **A `counter-reset` ended with its element**, so a heading that reset
  the sub-section counter left its following siblings counting on the
  outer one (CSS 2.1 §12.4.1: the scope is the element, its descendants
  and its following siblings) (M2).
- **A `nowrap` inline in a wrapping block wrapped at its spaces**: only the
  block's `white-space` decided (M3).
- **`pre-line` text lost the spaces at its ends**, not only those next to a
  line feed (M3).
- **A close-quote at depth 0 showed a mark** (M3).

### Left

- `content-172` (the rows of a monospace table are 2 px taller than the
  reference), `content-counter-004` (a `square` glyph against the list
  marker's drawn square).
- `::marker` content (`marker-quotes`, `nested-marker*`,
  `marker-dynamic-content-change`), gradients as `list-style-image`,
  `broken-symbols`.
- A wrapping inline in a `nowrap` block still does not wrap (only the
  block's `white-space` lets a line wrap at all).
