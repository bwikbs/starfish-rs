# Roadmap — Epic 94: continuous decorations, clipped shadows, cached glyphs

What Epic 93's integration and a profile of the Wikipedia local copy showed:

- **Underlines break at every space between words**: each word is its own
  text run and the space between belongs to none, so a multi-word link or an
  underlined paragraph draws one line per word. A decoration propagated from
  an ancestor (E93-M4) takes the text's own colour, style and thickness, not
  the decorating box's (CSS Text Decoration §3: "drawn … using the decorating
  box's color, style and thickness").
- **An outer `box-shadow` is not clipped out of the border box** (CSS
  Backgrounds §7.1: "the shadow is drawn outside the border edge only"), so it
  shows through a translucent or absent background.
- **Wikipedia (80 ms / frame, 59 ms / hover)**: style ≈40 % (rule matching
  21 %, `cascade_pseudo` 11 %, dropping `ComputedStyle`s ≈6 %), raster 26 %
  of which glyph rasterisation (fontdue, every glyph every frame) ≈10 %,
  layout 16 %. The rule index is rebuilt and the UA sheet re-parsed on every
  `style_tree` call; `:has()` re-walks each candidate's subtree.
- **Layout leftovers**: a flex item's definite main / cross size is not passed
  down as `cb_height` (Flexbox §9.8 rules 2–3), so `height:50%` inside a
  stretched or flexed item is `auto`; `position: fixed; height: 100%`
  resolves against the document, not the viewport; a table's explicit height
  is not distributed to its rows; grid stretch may ignore an item's own
  `height` (E93-M2 observation, unverified).

Planned for concurrent implementation; each milestone owns its files. Put new
tests in a `#[cfg(test)] mod e94_tests` at the end of a file you own (not
`layout/src/lib.rs`).

| Milestone | Scope | Files | Done-when | Status |
|-----------|-------|-------|-----------|--------|
| **E94-M1** | **Plan** (this file). | docs | — | ✅ |
| **E94-M2** | **Continuous text decorations**: an underline / overline / line-through spans the spaces between words of the same decorating box on a line (not the line's trailing space, nor across an atomic inline or a box that does not carry the decoration); a propagated decoration is drawn with the decorating box's color, style and thickness (carry them with `text_decoration_propagated`). | `paint` (display.rs `emit_text` and decoration helpers), `layout` (inline.rs only if a run must record its trailing space), `style` (computed.rs decoration fields only) | `<a href=#>one two three</a>` draws one continuous underline per line (tested); `<p style="text-decoration:underline;color:#000"><span style="color:red">x</span>` underlines `x` in black (tested); `demo.html` PNG byte-identical; examples / local copies compared (differences explained) | ✅ |
| **E94-M3** | **Clipped outer shadows**: an outer `box-shadow` is masked out of its (rounded) border box, so it never shows under the box; inset shadows unchanged. Opaque boxes should stay byte-identical except anti-aliased edge pixels (explain). | `paint` (raster.rs shadow paths, display.rs `emit_shadow` only if needed) | a translucent box with a shadow has the page colour inside its border box (tested, sharp and rounded); `demo.html` PNG byte-identical; examples / local copies compared; shadow page not slower | ✅ |
| **E94-M4** | **Glyph cache**: rasterised glyph coverage is cached across frames (key: font, glyph id, size, sub-pixel offset as used today), bounded in memory; output byte-identical. | `paint` (font.rs, and raster.rs glyph drawing only if needed) | every render byte-identical; Wikipedia `render` and `interact` lower (measured, alternating binaries); HN / rust-lang.org / `e82.html` not slower; memory bound tested | ✅ |
| **E94-M5** | **Cheaper style, round two** (byte-identical): profile first; cache the rule index and the parsed UA sheet across `style_tree` calls (with an exact key — a stale index is a correctness bug); memoise `:has()` results per call; cut `ComputedStyle` clones / drops on the cascade path (e.g. pseudo styles, `inherit_from`); whatever else the profile shows. | `style` (cascade.rs, rule_index.rs, lib.rs, matching.rs, ua.rs only to parse once — never add pseudo-classes to the UA sheet; computed.rs outside the decoration fields) | every test unchanged; all renders byte-identical; Wikipedia `render` ≥ 15 % and `interact` ≥ 20 % lower than the pre-epic binary; HN / rust-lang.org / `e82.html` not slower | ✅ |
| **E94-M6** | **Layout leftovers**: a flex item with a definite main size (fixed `flex-basis` + container size, or stretched cross size in a definite container) passes it down as `cb_height` (Flexbox §9.8); `position: fixed` percentage heights resolve against the viewport; a table's explicit height is distributed to its rows; verify / fix grid stretch vs an item's own `height`. | `layout` (flex.rs, table.rs, grid.rs, block.rs) | `<div style="display:flex;height:200px"><div><div style="height:50%">` → 100 (tested); column flex `flex:1` item in a 300 px container → child `height:100%` = item height (tested); `position:fixed;height:100%` = viewport height (tested); `<table style="height:200px">` with 2 rows → rows share 200 (tested); `demo.html` PNG byte-identical; examples / local copies compared | ✅ |
| **E94-M7** | **Integration**: local copies before / after (re-bench **all** local copies, interleaved with the pre-epic binary); `docs/examples/e94.html`; `docs/BENCH.md`; `docs/HANDOFF.md`. | docs | covered by the milestone tests | ✅ |

## Found and fixed during M7

- **The shape cache grew without bound** (`paint/src/font.rs`): its comment
  still said it lived for one render, but `Page` keeps its `FontDb` across
  frames, so a long-lived window (typing, animated text) kept every text it
  ever shaped. Capped at 50 000 texts, cleared when full
  (`e94_tests::shape_cache_is_bounded`).

Reported by the milestone agents, not fixed (Epic 95 backlog): `box-shadow:
inset` is parsed as an outer shadow (M3); a Wikipedia hover spends ≈45 % of
its time comparing the whole new `StyledTree` with the kept frame's
(`Page::render_changed`, M4's interact profile) — the next performance
target with incremental restyle; nested flex containers do not pass a
flexed / stretched size down; an absolutely positioned box with no
positioned ancestor resolves percentages against the document, not the
viewport (M6); wavy / dotted lines restart their pattern at each word (M2).

## Results

| Page (local copy, width 800) | Before Epic 94 | After |
|------------------------------|----------------|-------|
| Wikipedia "Web browser" | 81 ms / frame, 61 ms / hover | 50 ms / frame, 41 ms / hover; the tab toolbar's shadow no longer greys its transparent background |
| rust-lang.org | 26.1 ms / frame, 1.1 ms / hover | 20.0 ms / frame, 0.9 ms / hover; continuous link underlines |
| Hacker News | 22.4 ms / frame, 1.8 ms / hover | 15.9 ms / frame, 1.6 ms / hover |

Examples: `e7m2`, `e77`, `e78`, `e87`, `e91`, `e93` (and `e86`'s link list)
gain continuous underlines (M2); `e2m5` loses a faint shadow seam inside a
rounded card's border (M3); every other example is byte-identical. The HN
copy at width 1000 is byte-identical.

## Test pages (not committed — external content)

Recipes for local copies are in `docs/HANDOFF.md` §4.3 and
`docs/ROADMAP-epic90.md` "Test pages". Profiling: `docs/HANDOFF.md` §3. The
Wikipedia copy fetches some images from the network (an icon fetch can fail):
compare its renders over several runs, and give the gdb profiler ≥ 25 s of
warm-up.

## Non-goals (deferred)

- Incremental restyle / layout (only the affected subtrees on hover).
- Elliptical corner radii (every paint command carries one radius per corner).
- Length offsets from the right / bottom edge in `background-position`.
