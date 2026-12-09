# Roadmap — Epic 96: jQuery loads, viewport rasterisation, shared styles

What Epic 95's integration and a profile of the Wikipedia local copy showed:

- **jQuery 3.7.1 does not load**: its feature tests call
  `document.implementation.createHTMLDocument("").body` at load time, and
  there is no `document.implementation`, so the library throws before it
  defines `jQuery`. MediaWiki's `jquery` module fails the same way (seen since
  E95-M6 runs its module batches). jQuery is on a large share of real sites.
- **Wikipedia render (51 ms / frame)**: raster ≈37 % — the window shell and
  `bench` rasterise the whole page (800×8925 ≈ 28 MB allocated and filled per
  frame) although the window shows ≈800×600 of it; style ≈23 % with
  `ComputedStyle` clone / drop ≈11 % (each element owns a full copy, though
  most siblings compute identical styles); layout ≈16 %.
- **Paint leftovers**: percentage `border-radius` is always circular (every
  paint command carries one radius per corner); `text-shadow` keeps only its
  first shadow; a sharp box's outer shadow with spread gets rounded corners.

Planned for concurrent implementation; each milestone owns its files. Put new
tests in a `#[cfg(test)] mod e96_tests` at the end of a file you own (not
`layout/src/lib.rs`).

| Milestone | Scope | Files | Done-when | Status |
|-----------|-------|-------|-----------|--------|
| **E96-M1** | **Plan** (this file). | docs | — | ✅ |
| **E96-M2** | **jQuery loads and works**: `document.implementation` (`createHTMLDocument` with `<html><head><title><body>`, `createDocument` / `createDocumentType` / `hasFeature` as far as cheap) and whatever else jQuery 3.7.1 needs to load and run its core: `$(selector)`, `.text/.html/.attr/.prop/.css/.addClass/.append/.remove`, `.on/.off/.trigger` + delegated events, `$(fn)` ready, `$.ajax` over XHR, `.animate` / `.fadeOut` on timers, `$.Deferred`. Test against a scratch copy of `https://code.jquery.com/jquery-3.7.1.js` (not committed — external content); commit tests that reproduce each underlying API gap. | `js` | `document.implementation.createHTMLDocument('').body.innerHTML = '<form></form><form></form>'` gives 2 children (tested); each fixed gap has a test; jQuery 3.7.1 loads with no `[script error]` and a scripted page exercising the APIs above renders as expected (documented in the commit); the Wikipedia copy's `jquery` module error is gone or explained | ✅ |
| **E96-M3** | **Viewport rasterisation**: the window shell rasterises only the visible viewport (plus a margin) at the current scroll offset instead of the whole page, re-rasterising on scroll when the viewport leaves the rasterised band; `render` (PNG) keeps rasterising the whole page. `bench` reports the viewport frame too (e.g. a `viewport` row at the window height). Display-list commands outside the band are culled cheaply. | `paint` (lib.rs `Page` render entry points, raster.rs entry / culling only), `cli` (shell.rs, main.rs window doc, bench.rs) | viewport pixels byte-identical to the same rows of a full-page render at several scroll offsets incl. fixed / sticky elements, layers and shadows crossing the band edge (tested); Wikipedia window frame ≥ 50 % cheaper than the full-page render (measured); full-page `render` unchanged; smoke test 124; scrolling in the window works (manual check described) | ✅ |
| **E96-M4** | **Shared computed styles** (byte-identical): elements whose computed style equals another's share one allocation (e.g. `StyledTree` stores `Rc<ComputedStyle>`; a sibling / cousin style-sharing cache keyed on parent style + matched rules + no inline style / state, or interning after the cascade), so cloning / dropping / comparing styles gets cheap. Profile first. | `style` (lib.rs, cascade.rs, computed.rs outside the border-radius / shadow fields); keep `StyledTree::get` → `&ComputedStyle` so callers in `layout` / `paint` / `js` need no change | every test unchanged; all renders byte-identical; Wikipedia `render` ≥ 10 % lower, `interact` not slower; memory per styled tree lower (measured) | ✅ |
| **E96-M5** | **Paint leftovers**: elliptical corner radii (`border-radius: 50%` on 200×100 → 100×50 corners; `a / b` syntax) through the rounded-rect paths (fills, borders, clips, shadows, masks); `text-shadow` lists; a sharp box's spread shadow keeps sharp corners (CSS Backgrounds §7.1). Circular radii byte-identical. | `paint` (display.rs, raster.rs rounded-rect / shadow / clip paths), `style` (computed.rs border-radius / text-shadow fields, properties.rs their parsing) | `50%` on 200×100 paints an ellipse (pixel test); `border-radius: 10px / 20px` (tested); two text shadows (tested); sharp spread shadow corners (tested); circular-radius pages byte-identical; `demo.html` PNG byte-identical; examples / local copies compared | ✅ |
| **E96-M6** | **Cheaper layout** (byte-identical): profile layout on Wikipedia / HN / rust-lang.org and cut what shows (repeated text measuring / shaping per layout, allocations in line breaking, repeated intrinsic sizing in flex / table). | `layout` | every test unchanged; all renders byte-identical; Wikipedia layout time ≥ 25 % lower (measured by profile share and `render`); HN / rust-lang.org not slower | ✅ |
| **E96-M7** | **Integration**: local copies before / after (re-bench **all** local copies, interleaved with the pre-epic binary; re-run equivalence checks on the merged tree); `docs/examples/e96.html`; `docs/BENCH.md`; `docs/HANDOFF.md`. | docs | covered by the milestone tests | ✅ |

## Results and leftovers (M7)

- **M2**: jQuery 3.7.1 loads and its core works (selectors incl. its own
  `:first` / `:eq()` via `SyntaxError` fallback, events incl. delegated,
  `$.ajax`, `.animate`, `$.Deferred`). Wikipedia's `jquery` module error is
  gone; left: `PerformanceObserver` missing, `document.title` has no setter,
  one untraced "not a callable function" in a MediaWiki loader callback.
  Behaviour change: a selector our CSS parser drops (e.g. `::first-line`) now
  throws from `querySelectorAll` instead of matching nothing.
- **M3**: Wikipedia window rasterisation ≈85 % cheaper, but the whole frame
  only ≈23–35 % (style / layout / display list dominate) — the "≥ 50 %
  cheaper frame" target is met for rasterisation, not the frame. Viewport
  rows byte-identical to full renders at every scroll step on the three local
  copies. Pages with `backdrop-filter` still rasterise fully.
- **M4**: Wikipedia 4064 elements → 993 style allocations; render −16 %.
- **M5**: `e95.html` changes on purpose (sharp spread shadows). Transitions /
  keyframes interpolate only the horizontal radii; inner border radii shrink
  by the thinner adjacent border on both axes.
- **M6**: Wikipedia layout ≈42 % cheaper (`style_of` borrows, LTR / below
  U+0590 lines skip bidi analysis).

### Found and fixed during M7

Nothing: the five patches applied with only roadmap-row conflicts, and the
merged tree passed every test (2,476) with the golden PNG byte-identical;
all `docs/examples` and the HN / rust-lang.org copies render byte-identical
to the pre-epic binary except `e95` (above) and `e86` (random UUID).

## Test pages (not committed — external content)

Recipes for local copies are in `docs/HANDOFF.md` §4.3 and
`docs/ROADMAP-epic90.md` "Test pages". Profiling: `docs/HANDOFF.md` §3. The
Wikipedia copy fetches some images and (since E95-M6) module scripts from the
network: compare its renders over several runs, and give the gdb profiler
≥ 30 s of warm-up. A jQuery scratch copy: `curl -sL
https://code.jquery.com/jquery-3.7.1.js -o jquery.js`.

## Non-goals (deferred)

- Incremental layout (relayout only the boxes whose style changed).
- GPU rasterisation.
- Length offsets from the right / bottom edge in `background-position`.
