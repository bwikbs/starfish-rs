# Roadmap — Epic 93: percentage heights everywhere, cheaper pseudo cascade

What Epic 92's integration and a profile of the Wikipedia local copy showed:

- **Percentage heights still fall back to `auto`** in grid items, table cells
  and replaced elements (`<img style="height:50%">` in a 200 px box), and a
  `position: relative` box's percentage `top` / `bottom` resolves against the
  parent's running y cursor instead of its height. E92-M2 added
  `LayoutBox::cb_height` (the containing block's definite height) for blocks
  and flex; these paths do not read it yet.
- **Style is ≈58 % of a Wikipedia frame (118 ms) and of every hover (97 ms)**;
  half of it is `cascade_pseudo` — each element asks the rule index for each
  pseudo-element side and recomputes its ancestor feature set per call —
  plus `:has()` (`matching::has_descendant`). The rule index is rebuilt on
  every `style_tree` call.
- **Inline leftovers** (E91-M3 shortcuts): a float inside an inline box is
  placed at the paragraph top, not on its line; `<li><div>` (a block first
  child, no split) loses its marker; text decorations do not propagate into
  blocks split out of an inline (`<a href><div>text` is not underlined).
- **Paint leftovers**: `mix-blend-mode` layers and shadow masks / blurs are
  still page-sized; `background-repeat: space | round` repeat like `repeat`;
  percentage `border-radius` is always circular (not elliptical on a
  non-square box); the iframe / embed placeholder draws its grey outline inside
  a CSS border.
- **DOM / net leftovers**: `innerHTML` always parses in a body context
  (`<tr>` into a `<tbody>` is dropped); a `<base>` inserted or changed by a
  script is ignored; `form.action` without the attribute is "" (should be the
  document URL); `base.href` is not reflected; subresource errors after a
  prefetch are flattened to `LoadError::Network`.

Planned for concurrent implementation; each milestone owns its files. Put new
tests in a `#[cfg(test)] mod e93_tests` at the end of a file you own (not
`layout/src/lib.rs`).

| Milestone | Scope | Files | Done-when | Status |
|-----------|-------|-------|-----------|--------|
| **E93-M1** | **Plan** (this file). | docs | — | ✅ |
| **E93-M2** | **Percentage heights in grid and table, relative offsets**: a grid item's containing block is its grid area — its definite height (a fixed / resolved row track sum, or the stretched area) is the item's `cb_height`; a table cell with a specified height (or in a row with one) gives its children a definite height (CSS 2.1 §17.5.3 as browsers do); a percentage `height` on a table / row resolves against a definite containing block; `position: relative` percentage `top` / `bottom` resolve against the containing block's height when definite, else `auto` (CSS 2.1 §9.4.3). | `layout` (grid.rs, table.rs, block.rs relative offset only) | `<div style="display:grid;grid-template-rows:200px"><div><div style="height:50%">` → 100 px (tested); `<td style="height:120px"><div style="height:100%">` → 120 px (tested); `position:relative;top:10%` in a 300 px parent moves 30 px (tested); `demo.html` PNG byte-identical; examples and the local copies compared before / after (differences explained) | ✅ |
| **E93-M3** | **Cheaper style cascade** (byte-identical): `cascade_pseudo` asks the index only for pseudo sides that have rules and skips the element when none can match (before computing anything per element); an element's ancestor feature set is computed once per element (shared by its own and its pseudos' matching), or incrementally down the tree; `:has()` matching avoids re-walking the same subtree per candidate where it can; the rule index is cached with the sheet set across `style_tree` calls (keyed so a changed sheet list rebuilds it). Profile first (HANDOFF §3) and fix what the profile shows. | `style` (cascade.rs, rule_index.rs, lib.rs, matching.rs) | every test passes unchanged; Wikipedia / HN / rust-lang.org local copies and every `docs/examples/*.html` byte-identical before / after; Wikipedia `render` median ≥ 25 % lower and `interact` ≥ 30 % lower; HN / `e82.html` not slower; `demo.html` PNG byte-identical | ✅ |
| **E93-M4** | **Inline leftovers**: a float inside an inline box is placed on the line where it occurs (CSS 2.1 §9.5.1 rule: its top no higher than the current line box — lines after it wrap around it); `<li>` whose first child is a block gets its marker on that block's first line; `text-decoration` lines propagate to in-flow block descendants split out of an inline (and generally to in-flow children of a decorated block, if not already) (CSS Text Decoration §3); a replaced element's percentage `height` resolves against `cb_height` (the `inline.rs` shortcut). | `layout` (inline.rs, boxtree.rs) — if decoration propagation needs the style or paint crate, do it in the least invasive place and say so | `<p>aaa … <span>x<b style="float:right;width:20px;height:20px"></b></span>` on the 3rd line → the float's top is that line's top (tested); `<ul><li><div>x` paints a marker (tested); `<a href=#><div>t</div></a>` underlines `t` (tested); `<div style="height:200px"><img style="height:50%">` → 100 px (tested); `demo.html` PNG byte-identical | ✅ |
| **E93-M5** | **Paint leftovers**: `mix-blend-mode` layers composite / blend only their bounds (byte-identical); shadow masks and blurs are allocated over the shadow's bounds plus blur radius, not the page (byte-identical away from the page edge — explain any edge difference); `background-repeat: space | round` (CSS Backgrounds §3.4); elliptical percentage `border-radius` (`50%` on 200×100 → 100×50 ellipse corners) where the painter supports elliptical corners, else document; the iframe / embed placeholder outline is not drawn when the element has a CSS border. | `paint` (raster.rs, display.rs), `style` (only if `space`/`round` or elliptical radii need a computed value) | blend / shadow pages byte-identical before / after with a speed-up on a page of 50 blended or shadowed boxes (measured); `space` / `round` tiles tested; elliptical radius tested or documented; `demo.html` PNG byte-identical | ✅ |
| **E93-M6** | **DOM / net leftovers**: `innerHTML` / `insertAdjacentHTML` parse with the context element (HTML §13.4 fragment parsing: `<tr>` into a `<tbody>`, `<td>` into a `<tr>`, `<option>` into a `<select>`); the script-side base URL follows `<base>` elements a script inserts or changes; `form.action` defaults to the document URL; `base.href` reflects; subresource load errors keep their kind through the prefetching / caching loader. | `html`, `js`, `net` | `tbody.innerHTML = '<tr><td>a'` makes a row (tested); a script appending `<base href=sub/>` then `fetch('x')` requests `sub/x` (tested); `form.action` with no attribute = document URL (tested); a 404 after prefetch reports `NotFound` (tested); `demo.html` PNG byte-identical | ✅ |
| **E93-M7** | **Integration**: local copies before / after (re-bench **all** local copies, interleaved with the pre-epic binary — milestone agents only bench their own pages); `docs/examples/e93.html`; `docs/BENCH.md`; `docs/HANDOFF.md`. | `cli`, docs | covered by the milestone tests; `render` PNG byte-identical | ✅ |

## Found and fixed during M7

- **Line boxes repainted their element's background and box-shadow**
  (`paint/src/display.rs` `emit_box`): a `LineBox` (and an anonymous block)
  carries its element's style ref, so every line painted the element's
  shadow and background again over its own rect. Opaque backgrounds hid it;
  a translucent one came out doubled (`rgba(255,0,0,.3)` drew as 51 %), a
  gradient restarted on each line, and a `box-shadow` drew a band under each
  line. Now only the principal box paints (`e93_tests::
  line_boxes_do_not_repaint_the_element_box`; `e2m5`, `e13m4` and 118 px of
  a Wikipedia table header change). Reported by the M5 agent.
- The E92-M2 `shortcut:` in `block.rs` (grid / table pass no `cb_height`)
  was stale after M2; reworded.

Noticed, not fixed (Epic 94 backlog): underlines break at the spaces between
words (each word is its own text run, the space belongs to none — needs a
line-level decoration pass); an outer `box-shadow` is not clipped out of the
border box, so it shows through a translucent background; a propagated
decoration takes the text's colour, not the decorating box's (E93-M4
shortcut).

## Results

| Page (local copy, width 800) | Before Epic 93 | After |
|------------------------------|----------------|-------|
| Wikipedia "Web browser" | 121 ms / frame, 98 ms / hover | 80 ms / frame, 59 ms / hover; table header without a doubled translucent band |
| rust-lang.org | 25.3 ms / frame, 1.2 ms / hover | same (within noise) |
| Hacker News | 21.7 ms / frame, 2.0 ms / hover | same (within noise) |

Examples: `e7m2` and `e91` gain underlines on content inside links (M4),
`e2m5` and `e13m4` lose the per-line shadow / background bands (M7); every
other example is byte-identical (`e86` is random). The HN and rust-lang.org
copies at width 1000 are byte-identical.

## Test pages (not committed — external content)

Recipes for local copies are in `docs/HANDOFF.md` §4.3 and
`docs/ROADMAP-epic90.md` "Test pages". Profiling: `docs/HANDOFF.md` §3. The
Wikipedia copy fetches some images from the network (its load takes seconds,
and an icon fetch can fail): compare its renders over several runs, and give
the gdb profiler ≥ 25 s of warm-up.

## Non-goals (deferred)

- Incremental restyle / layout (only the affected subtrees on hover).
- Length offsets from the right / bottom edge in `background-position`
  (needs a calc-capable `LengthPct`).
- Glyph rasterisation caching (≈1 % of the Wikipedia frame now).
