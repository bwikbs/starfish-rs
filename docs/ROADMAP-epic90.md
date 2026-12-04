# Roadmap — Epic 90: real-site layout fidelity II, faster page loads

What rendering Hacker News, rust-lang.org and Wikipedia after Epic 89 showed:

- **Column flex with `flex: 1` collapses.** `flex: 1` is `flex-basis: 0%`;
  against an auto-height column container that percentage must act as
  `content` (Flexbox §9.2.3), but resolves to 0, and a container's
  `min-height` never becomes free space. The "sticky footer" pattern
  (`body { display: flex; flex-direction: column; min-height: 100vh }`,
  `main { flex: 1 }`) gives `main` a height of 0: rust-lang.org draws its whole
  page on top of the footer.
- **Blocks inside inline elements are not split out** (CSS 2.1 §9.2.1.1):
  `<a href><div style="width:10px;height:10px">` measures 0 px — Hacker News'
  vote arrows are missing; card-links (`<a><div class=card>`) break.
- **Out-of-flow / percentage-sized replaced elements and form controls**:
  `<input type=checkbox style="position:absolute; width:100%; height:100%">`
  stays in flow, and its `height: 100%` resolves against the *width* (684 px);
  an absolutely positioned `<img style="width:100%;height:100%">` is 0×0.
  Wikipedia's (Vector 2022) dropdown checkboxes leave a ≈700 px blank band at
  the top.
- **No quirks mode.** Hacker News has no doctype; in quirks mode tables do not
  inherit `text-align` (HTML §15.3.2 quirks), so its `<center>`-wrapped table
  keeps titles left-aligned. We centre every title.
- **Paint layers are full-page.** Clip / opacity / filter / transform layers
  each allocate a pixmap the size of the page: 60 `overflow: hidden` boxes cost
  ≈100 ms per frame.
- **Subresources load one at a time** and `<base href>` is ignored. Hacker
  News renders in 0.12 s from a local copy and ≈2 s over the network;
  rust-lang.org ≈4.5 s.

Fixed in M1: the `font-size` longhand now takes the size keywords
(`x-small` … `xxx-large`, `larger`, `smaller`) — before, only the `font`
shorthand did.

Planned for concurrent implementation. No shared interface is needed: each
milestone owns its files. M3 and M4 both edit `layout/src/boxtree.rs`, in
different functions (M3: inline-box construction / children; M4: the
replaced-element and form-control branch of `build_box` and the out-of-flow
decision) — keep edits local. Put new tests in a `#[cfg(test)] mod e90_tests`
at the end of a file you own (not `layout/src/lib.rs`).

| Milestone | Scope | Files | Done-when | Status |
|-----------|-------|-------|-----------|--------|
| **E90-M1** | **Plan** (this file) + `font-size` longhand keywords. | docs, `style` (properties.rs) | keyword test; `demo.html` PNG byte-identical | ✅ |
| **E90-M2** | **Flex with indefinite and clamped container sizes** (Flexbox §9.2–§9.4): a percentage `flex-basis` against an indefinite container main size acts as `content`; a column container with `height: auto` gets its used main size from its items' hypothetical sizes clamped by its `min-height` / `max-height`, and flexible lengths are resolved against that size (so `min-height: 100vh` is shared out by `flex-grow`); `flex: 1` items in a definite-height column keep working; row containers unchanged. | `layout` (flex.rs) | sticky footer: `body{display:flex;flex-direction:column;min-height:100vh;margin:0}` `main{flex:1}` + footer → main fills the viewport minus the footer, footer at the bottom; an auto-height column with `flex:1` items gives them their content heights (not 0) (tested); the rust-lang.org local copy (§ test pages) shows its sections above the footer; `demo.html` PNG byte-identical | ✅ |
| **E90-M3** | **Block-in-inline splitting** (CSS 2.1 §9.2.1.1): an inline box that contains block-level boxes is split around them — the inline content before / after each block goes into anonymous block boxes, the block becomes a sibling, all inheriting the inline element's style; the inline element's decorations (E88-M3 background / border / padding) appear on its inline parts (start edge on the first, end edge on the last); hit testing / link activation still finds the `<a>` for its block parts. | `layout` (boxtree.rs inline construction, inline.rs if needed) | `<a href=#><div style="width:10px;height:10px;background:#999"></div></a>` lays out a 10×10 box; `<span style="color:red">a<div>b</div>c</span>` → `a`, `b`, `c` on three lines, all red (tested); the Hacker News local copy shows its vote arrows; `demo.html` PNG byte-identical | ✅ |
| **E90-M4** | **Out-of-flow and percentage-sized replaced elements and form controls**: `position: absolute / fixed` and `float` on `<input>` (all types, incl. checkbox / radio), `<textarea>`, `<button>`, `<select>`, `<img>`, `<svg>`, `<canvas>`, `<video>` take them out of flow like any box; their percentage `width` / `height` resolve against the containing block (abs-pos: its padding box), and an in-flow percentage `height` with an auto-height containing block acts as `auto` (never against the width); `inset` + `width/height: auto` on an abs-pos replaced element uses its intrinsic size (CSS 2.1 §10.3.8, §10.6.5). | `layout` (boxtree.rs replaced / form-control branch, block.rs abs-pos and replaced sizing, form.rs) | an abs-pos checkbox with `width:100%;height:100%` takes no flow space and covers its `position:relative` parent; an abs-pos `<img style="width:100%;height:100%">` fills its containing block; an in-flow `<input style="height:100%">` in an auto-height parent keeps its natural height (tested); the Wikipedia local copy has no blank band above "Web browser"; `demo.html` PNG byte-identical | ✅ |
| **E90-M5** | **Quirks mode** (HTML §13.2.6.4.1, §15.3): the tokenizer keeps a doctype's public / system identifiers and force-quirks flag; the tree builder sets the document mode (no doctype, or a legacy public id → quirks; HTML 4.01 Frameset / Transitional with a system id → limited quirks; `<!DOCTYPE html>` → no-quirks) on the `Document`; in quirks mode a `<table>` start tag does not close an open `<p>`, and the style system adds the quirks UA rules: `table { font-weight: initial; font-style: initial; font-variant: initial; font-size: initial; line-height: initial; white-space: initial; text-align: initial }` (no pseudo-classes in the UA sheet — they turn the cascade cache off). | `html` (tokenizer, tree_builder), `dom` (document mode), `style` (ua.rs, lib.rs) | no doctype: `<center><table><tr><td>t` → the cell's `text-align` is `start`; with `<!DOCTYPE html>` it is `center` (tested); `<p><table>` keeps the table inside the `p` in quirks mode only (tested); the cascade-cache tests pass; the Hacker News local copy shows left-aligned titles; `demo.html` PNG byte-identical | ✅ |
| **E90-M6** | **Bounded paint layers**: clip, clip-path, opacity / filter / blend / mask, transform, background-clip:text and SVG clip / mask layers allocate a pixmap covering only the area they can affect (their bounds ∩ the canvas, transformed for transform layers), not the whole page, and composite only that area. | `paint` (raster.rs, display.rs if a command needs its bounds) | a page of 60 `overflow:hidden` boxes renders ≤ 10 ms per frame in release (≈100 ms on main); every paint test and golden byte-identical; `docs/examples/*.html` renders unchanged (compare e8x / e89 PNGs before / after); Hacker News and `e82.html` not slower | ✅ |
| **E90-M7** | **Concurrent subresource loading + `<base href>`**: `ResourceLoader::prefetch(&self, urls: &[Url])` (default no-op; forwarded by the `Rc` / `&` impls and `CachingLoader`, which stores the results); `RouterLoader` fetches http(s) URLs concurrently (a few threads, `std::thread::scope`); page load prefetches every `<link rel=stylesheet>`, `<script src>` and `<img src>` before the existing sequential pass, then the stylesheets' `@font-face` / background-image URLs once parsed. `<base href>` (first one, resolved against the document URL) becomes the base for resources, links and forms; `location` stays the document URL. | `net` (loader.rs, router.rs, http.rs, cache.rs), `paint` (lib.rs page load) | a test loader shows the prefetched URLs fetched concurrently and each fetched once (tested); `<base href>` changes where a relative stylesheet / image / link resolves (tested); release `render https://news.ycombinator.com` wall time before / after in the commit message; `demo.html` PNG byte-identical | ✅ |
| **E90-M8** | **Integration**: Hacker News, rust-lang.org and Wikipedia (local copies) before / after; example page `docs/examples/e90.html`; `docs/BENCH.md` re-measured; `docs/HANDOFF.md` updated. | `cli`, docs | covered by the milestone tests; `render` PNG byte-identical || ✅ |

## Found and fixed during M8

- **Element effects applied once per box, not per line / text box**
  (`paint/src/display.rs` `collect_inflow`, `paint/src/lib.rs` `HitWalk`):
  line, anonymous and text boxes borrow their block's style ref, so a block's
  `transform`, `opacity` / `filter` layer, `clip-path`, overflow clip and scroll
  offset were applied again by each of them — text in a
  `transform: translateX(100px)` block moved 300 px, text in an
  `opacity: 0.5` block faded to 1/8 (`docs/examples/e5m3.html` drew its labels
  and background fragments off the boxes). `owns_effects` keeps them on the
  element's own box; under an inline box fragment the content still applies
  them (E88-M3).
- **SVG background images** (`display.rs` `emit_bg_image`):
  `background-image: url(x.svg)` painted nothing (only `<img src=x.svg>` used
  the parsed SVG); tiles now go through the inline-SVG painter — Hacker News'
  vote arrows (M3's done-when needed it).
- **A block-level replaced child of an inline element** (`<a><img
  style="display:block">`, logo / card links) is split out of the line like
  other blocks (`boxtree.rs` `replaced_box`); an abs-pos / floated one still
  stays on the line (shortcut: the inline pass drops out-of-flow children of
  inline boxes — also true for non-replaced ones, pre-existing).

## Results

| Page (local copy) | Before Epic 90 | After |
|-------------------|----------------|-------|
| Hacker News | titles centred, no vote arrows, 53 ms / frame | titles left, arrows, 30 ms / frame |
| rust-lang.org | sections drawn over the footer (page 1367 px) | sections stacked above the footer (7117 px) |
| Wikipedia "Web browser" | ≈700 px blank band, heading at y≈845 | heading at y≈130 |
| 60 `overflow: hidden` boxes | 100 ms / frame | 3.8 ms / frame |

## Test pages (not committed — external content)

Recipes for local copies of Hacker News and rust-lang.org are in
`docs/HANDOFF.md` §4.3. Wikipedia:

```sh
curl -sL https://en.wikipedia.org/wiki/Web_browser -o wb.html
python3 -c "s=open('wb.html').read();s=s.replace('href=\"/w/','href=\"https://en.wikipedia.org/w/').replace('src=\"/w/','src=\"https://en.wikipedia.org/w/').replace('src=\"//','src=\"https://');open('local.html','w').write(s)"
```

Element boxes can be read without a layout dump: append
`<script>console.log(document.querySelector(SEL).getBoundingClientRect().top)</script>`
to a page — `render` prints `[console] …` lines.

## Non-goals (deferred)

- Other quirks (line-height calculation quirk, body height quirk, unitless
  lengths, hashless colours in CSS).
- `display: contents` / `flex` interactions beyond what exists; `flex-basis:
  content` keyword; `aspect-ratio` on flex items.
- HTTP/2, connection limits per host, priorities, streaming parse.
- Paint layer caching across frames.
