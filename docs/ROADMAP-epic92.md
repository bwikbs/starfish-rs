# Roadmap — Epic 92: box-model completeness, cheaper repaints

What Epic 91's integration and a profile of the Wikipedia local copy showed:

- **A block's percentage `height` never resolves.** `calculate_block_height`
  (`layout/src/block.rs`) treats every percentage (and `calc()` with one) as
  `auto`: `<div style="height:300px"><div style="height:100%">` is
  content-high, and `html, body { height: 100% }` gives nothing. E91-M2 added a
  flex-only workaround (`flex.rs` `definite_height`, which walks the DOM and
  re-reads styles). CSS 2.1 §10.5: a percentage height resolves against the
  containing block's height when that height is definite (specified without
  depending on content — a px height, a resolvable percentage, an abs-pos box
  with both insets, the initial containing block = the viewport), else `auto`.
  `min-height` / `max-height` percentages likewise (else `0` / `none`).
- **Replaced elements have no box model.** `<img>`, `<svg>`, `<canvas>`,
  `<video>` (and `<iframe>`/`<embed>` placeholders) paint no `background`,
  `border` or `padding`, and their padding / border take no layout space on a
  line: `<img style="width:40px;border:3px solid;padding:5px">` occupies 40 px
  and draws no frame. `border-radius` on an image (avatars) does not clip it.
- **Every interaction repaints the whole page.** The window shell re-runs
  style → layout → paint for any hover change on a page with `:hover` rules;
  Wikipedia (800×8763) costs ≈380 ms per hover, ≈70 % of it rasterising the
  full-page pixmap, though most hovers change no computed style at all.
- **Raster cost.** Of that 70 %, `fill_rect` / `draw_pixmap` (layer
  composites) on full-page areas dominate; commands outside the area a layer
  or clip can affect are still rasterised.
- Smaller gaps: an http(s) SVG image whose path has no `.svg` is decoded as
  raster and fails (no `Content-Type` sniffing); `img.src` / `a.href` return
  the raw attribute instead of the resolved URL; the tree builder's
  `p_in_scope` ignores button-scope boundaries other than table ones.

Planned for concurrent implementation; each milestone owns its files. M2 and
M3 both touch `layout/src/block.rs`: M2 the height path
(`calculate_block_height`, containing-block plumbing in `layout_block_sized` /
`layout_block_children`), M3 only `replaced_used_size` / the `replaced_block`
override — keep edits local. Put new tests in a `#[cfg(test)] mod e92_tests`
at the end of a file you own (not `layout/src/lib.rs`).

| Milestone | Scope | Files | Done-when | Status |
|-----------|-------|-------|-----------|--------|
| **E92-M1** | **Plan** (this file). | docs | — | ✅ |
| **E92-M2** | **Percentage heights** (CSS 2.1 §10.5, §10.7): a block's definite content height (px `height`, a percentage of a definite height, `calc()` with a percentage of one, an abs-pos box sized by both insets, the root against the viewport height) is known before its children are laid out and passed down as the containing block height; `height`, `min-height`, `max-height` percentages resolve against it, else act as `auto` / `0` / `none`. Replace E91-M2's `flex.rs` `definite_height` DOM walk with the new path where it covers the same cases (flex containers, stretched row items, §9.8). Abs-pos boxes keep resolving against their containing block's padding box. | `layout` (block.rs height path, lib.rs root / viewport height, flex.rs) | `<div style="height:300px"><div style="height:100%">` → 300 px (tested); `html,body{height:100%;margin:0}` + `<div style="height:50%">` → half the viewport height (tested); percentage height in an auto-height parent stays content-high (existing tests); `min-height:50%` in a 200 px parent → ≥ 100 px (tested); E91-M2 flex tests still pass; `demo.html` PNG byte-identical; the HN / rust-lang.org / Wikipedia local copies compared before / after (differences explained) | ✅ |
| **E92-M3** | **Box model for replaced elements**: on a line and as a block (`replaced_block`), an `<img>` / `<svg>` / `<canvas>` / `<video>` / `<iframe>` / `<embed>` box's padding and border take layout space around its content size (box-sizing respected); paint emits its background (incl. `background-image`), border (incl. `border-radius`) and box-shadow like any element box, with the image content drawn in the content box and clipped by `border-radius` (inner radius). Form controls already drawing their own chrome keep working. | `layout` (inline.rs replaced sizing, block.rs `replaced_used_size` only), `paint` (display.rs replaced paint) | `<img style="width:40px;height:40px;border:3px solid blue;padding:5px">` lays out 56×56 and paints a blue frame with the image inset by 8 px (tested); a `border-radius:50%` image is clipped to a circle (tested); `demo.html` PNG byte-identical; `docs/examples/*.html` renders unchanged except where an image has a border / padding / background (list them) | ✅ |
| **E92-M4** | **Reuse the frame when an interaction changes no style**: `Page::render` keeps the previous frame's styled tree and output; when the DOM did not change structurally / textually since then (only the user-interaction state — hover / active / focus — may differ: `Document::mutation_version` is bumped by interaction state too, so track that separately), the viewport width and animation clock are the same, no animation / transition is running, and the new styled tree equals the previous one, it returns the previous frame without layout and paint. Exact: any style difference falls back to the full path. | `paint` (lib.rs `Page`), `dom` (a content-only mutation counter, if needed), `style` (`PartialEq` on `StyledTree`, if needed) | a hover over an element no `:hover` rule matches returns the cached frame (tested, e.g. by counting layouts or comparing pixmap identity); a hover that changes a colour re-renders (tested); a script DOM change re-renders (tested); `bench` `interact` on the Wikipedia local copy ≤ ½ of before; `demo.html` PNG byte-identical | ✅ |
| **E92-M5** | **Small resource / DOM fixes**: an SVG image is recognised by its response `Content-Type: image/svg+xml` (and by sniffing a leading `<svg` / `<?xml` when the type is missing) as well as by a `.svg` path / `data:image/svg+xml`; `img.src`, `a.href`, `link.href`, `script.src` (and other URL-reflecting IDL attributes the js crate exposes) return the URL resolved against the document base URL; `p_in_scope` uses the full button-scope boundary set (HTML §13.2.4.2). | `paint` (image_store.rs), `js`, `html` (tree_builder.rs) | an http-style loader serving `logo` with `image/svg+xml` paints as SVG (tested); `<base href="http://x/y/"><img src=a.png>` → `img.src == "http://x/y/a.png"` (tested); `<p><button><p>` / `<p><object><p>` cases follow the spec (tested); `demo.html` PNG byte-identical | ✅ |
| **E92-M6** | **Rasterise less**: in `raster.rs`, skip commands whose bounds do not intersect the current clip / layer area (cull), avoid compositing or clearing more than a layer's painted area, and fix any other hot spot a gdb sampling profile of the Wikipedia local copy shows in the raster path. Byte-identical output. | `paint` (raster.rs) | every paint test passes unchanged; every `docs/examples/*.html` and the three local copies render byte-identical before / after; Wikipedia local copy `render` median at least 25 % lower; HN / `e82.html` not slower | ✅ |
| **E92-M7** | **Integration**: local copies before / after; `docs/examples/e92.html`; `docs/BENCH.md`; `docs/HANDOFF.md`. | `cli`, docs | covered by the milestone tests; `render` PNG byte-identical | ✅ |

## Found and fixed during M7

- **The `background` shorthand dropped position, size, repeat, attachment and
  boxes** (`style/src/properties.rs` `apply_background_shorthand`): only the
  colour and images were kept — a documented MVP limit since the longhands
  were added — so `url(i.svg) right center/contain no-repeat` tiled the image
  at its intrinsic size from the top-left. Each image layer now takes its comma
  group's `<position> [/ <size>]`, repeat (one or two keywords), attachment and
  `<box>` keywords (`properties::e92_tests::background_shorthand_layer_parts`).
  Found through Wikipedia's citation lock icons: once E91-M7 / E92-M5 let the
  icon load, each link drew a row of overlapping locks over its text.
- **3- / 4-value `<position>`** (`parse_position`, shared by
  `background-position`, `mask-position`, `object-position`,
  `transform-origin`, gradient `at`): `right 10% bottom 5px` read the offsets
  as the other axis. An edge keyword followed by a length / percentage is now
  its offset when the value has 3 or 4 parts (`position_edge_offsets`);
  shortcut: a length offset from the right / bottom edge is dropped
  (`LengthPct` has no calc).
- **M4 copied the page pixmap on every full render** (≈7 ms on rust-lang.org's
  800×7117 page, +27 %). The kept frame now holds only its inputs;
  `Page::render` always renders, and the new `Page::render_changed` returns
  `None` when the frame the caller already has would come out the same — the
  window shell (`Doc::render_changed`) and `bench`'s `interact` use it.
- **M6's memset of the white page made later drawing slower** (rust-lang.org
  +2.5 ms / frame; a large glibc `memset` streams past the cache, so the
  first draws missed). Back to `Pixmap::fill`; the bounded mask layers keep
  Wikipedia at ≈118 ms.
- Wikipedia's render was nondeterministic at width 1000: the lock icon comes
  from `upload.wikimedia.org` and the fetch sometimes fails — not an engine
  bug, but compare such pages over several runs.

## Results

| Page (local copy, width 800) | Before Epic 92 | After |
|------------------------------|----------------|-------|
| Wikipedia "Web browser" | 376 ms / frame, 375 ms / hover; floated footer icons cut off; one lock icon per text segment | 118 ms / frame, 97 ms / hover; footer icons shown; one lock per link |
| rust-lang.org | 25.5 ms / hover | 1.2 ms / hover; footer icons spaced by their padding |
| Hacker News | 22 ms / hover | 2.1 ms / hover; the logo's white frame |

## Test pages (not committed — external content)

Recipes for local copies are in `docs/HANDOFF.md` §4.3 and
`docs/ROADMAP-epic90.md` "Test pages". Profiling: `docs/HANDOFF.md` §3
"성능 측정 요령" (gdb sampling).

## Non-goals (deferred)

- Incremental layout / partial restyle (M4 only skips work when nothing
  changed); viewport-only rasterisation (the shell blits a full-page pixmap on
  scroll).
- Text-decoration propagation into blocks split out of an inline; a float
  inside an inline placed on its own line rather than at the paragraph top.
- `object-fit` / `object-position` changes beyond what exists.
