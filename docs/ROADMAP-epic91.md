# Roadmap — Epic 91: real-site layout fidelity III, restyle cost

What rendering Hacker News, rust-lang.org and Wikipedia (local copies, width
1000) after Epic 90 showed:

- **Flex items with a percentage width lay their content out at the wrong
  width.** `flex.rs` `layout_item` lays a row item out with a containing width
  of `used_main`, so the item's own `width: 30%` resolves again against that
  (30 % of 30 %): rust-lang.org's 30 % hero column (≈293 px) lays its
  `width:100%` "Get Started" button and its paragraph out at ≈88 px — the text
  spills out of the yellow button and "Version 1.100.1" wraps. The same path
  ignores grow / shrink for any non-auto width (a `width: 300px` item shrunk to
  200 px lays its children out at 300 px).
- **`height: 100%` flex containers** in a definite-height parent are 0 px high
  (`layout_flex` `explicit_h` resolves against `containing.content.height`,
  which is the cursor-relative 0 there).
- **Out-of-flow children of inline elements**: `<span>y<b
  style="position:absolute">` and `<span><b style="float:right">` are 0×0 and
  not painted; a block-level abs-pos box split out of an inline
  (`<p style="position:relative"><span><div style="position:absolute;top:0">`)
  is placed at the page top instead of the `p`'s top. `<li><a><div>` loses its
  list marker.
- **SVG images without a `viewBox` are not scaled**: rust-lang.org's logo
  (`<svg width=144 height=144>`, no viewBox) drawn in an 80×80 `<img>` paints
  at 144 px over the navigation. Browsers synthesise `viewBox="0 0 w h"` for
  SVG-as-image. An abs-pos `<img>` is classified in-flow by `display.rs`
  `role()`, so its `z-index` / paint order is ignored.
- **Restyle is the frame cost on big pages.** Wikipedia "Web browser" renders
  at ≈865 ms / frame (release, width 800); a gdb sampling profile puts ≈65 % of
  it in `style_tree`: every element tests every rule (`compute_matches`), and
  `cascade_pseudo` scans every rule again per pseudo side, calling
  `Selector::pseudo_element()` (a reverse walk of the selector) per selector
  per element. The page restyles each frame because its sheets use `:hover`.
- **DOM compat gaps**: `document.compatMode` and `doctype.publicId` /
  `systemId` are undefined; `innerHTML` parses fragments as quirks even in a
  no-quirks document; `<script src>` resolves against the document URL, not
  `<base href>`.

Planned for concurrent implementation. No shared interface: each milestone
owns its files. M2 and M3 may both touch `layout/src/block.rs` — M2 only adds a
helper (a forced used width for `layout_block`), M3 only the abs-pos static
position / containing block of boxes split out of inlines; keep edits local.
Put new tests in a `#[cfg(test)] mod e91_tests` at the end of a file you own
(not `layout/src/lib.rs`).

| Milestone | Scope | Files | Done-when | Status |
|-----------|-------|-------|-----------|--------|
| **E91-M1** | **Plan** (this file). | docs | — | ✅ |
| **E91-M2** | **Flex item used sizes reach their content** (Flexbox §9.4, §9.8): a row item is laid out at its used main size whatever its `width` (percentage, `calc()`, px shrunk / grown by the flex algorithm) — its own percentages (width, padding, margins) resolve against the flex container's content width, its children see the used width; a column item's cross size likewise. A `height: 100%` (or other percentage) flex container resolves against a definite-height parent like a block does. A row item stretched to a definite line cross size gives its children a definite height (percentage heights resolve) (§9.8 rule 1). | `layout` (flex.rs, block.rs helper only) | `<div style="display:flex;width:600px"><div style="width:70%"></div><div style="width:30%"><a style="display:inline-block;width:100%">` → the `a` is 180 px wide (tested); a `width:300px` item in a 200 px container with `flex-shrink:1` lays a `width:100%` child out at 200 px (tested); `<div style="height:300px"><div style="display:flex;height:100%">` is 300 px high (tested); rust-lang.org's "Get Started" text fits its button; `demo.html` PNG byte-identical | ✅ |
| **E91-M3** | **Out-of-flow children of inline boxes** (CSS 2.1 §9.3, §10.1): an absolutely positioned or floated child of an inline element (inline-level or block-level, replaced or not) is laid out like one of a block — abs-pos at its static position against its real containing block (the nearest positioned ancestor, inline ancestors included as far as the existing CB logic goes), floats placed by the float context of the enclosing block — instead of being dropped (0×0) or placed at the page origin; an `<li>` whose first content is a block split out of an inline (`<li><a><div>`) keeps its marker. | `layout` (boxtree.rs, inline.rs, block.rs abs-pos static position only) | `<p style="position:relative;margin:20px 0">x<span>y<b style="position:absolute;left:50px;width:20px;height:20px">` → the `b` is 20×20 at (50, p.top + its static y) (tested); `<p style="position:relative">x<span><div style="position:absolute;top:0">` → the div's top is the p's top (tested); `<span>y<b style="float:right;width:20px;height:20px">z` → the float is 20×20 at the right edge (tested); `<ul><li><a><div>card` paints a marker (tested); `demo.html` PNG byte-identical | ✅ |
| **E91-M4** | **Indexed selector matching** (restyle cost): the cascade looks up candidate rules per element instead of testing every rule — an index built once per sheet set (per `style_tree` call or cached with the sheets) buckets each selector by its rightmost compound's id / class / tag (else universal) and by pseudo-element; `compute_matches` / `cascade_pseudo` test only candidates and keep source order, specificity and layer order exactly; a selector's pseudo-element is computed once, not per match. Results must be byte-identical. | `style` (cascade.rs, lib.rs, a new module), `css` (selector.rs if a cached accessor is needed) | every style / layout / paint test passes unchanged; Wikipedia, Hacker News, rust-lang.org local copies and every `docs/examples/*.html` render byte-identical before / after; Wikipedia local copy (width 800, release `bench`) render median ≤ ½ of before (≈865 ms); HN and `e82.html` not slower; `demo.html` PNG byte-identical | ✅ |
| **E91-M5** | **DOM compat**: `document.compatMode` (`"BackCompat"` in quirks, else `"CSS1Compat"`); `DocumentType.publicId` / `systemId` (E90-M5 kept them on the tokenizer — carry them to the DOM node); `innerHTML` / `insertAdjacentHTML` / `outerHTML` setters parse in the owner document's mode (a no-quirks document keeps `<p><table>` closing the `p`); `<script src>` (and other script-side URL resolution: `fetch`, `XMLHttpRequest`, `new Image().src`, `a.href`) resolve against the document's base URL (first `<base href>`), while `location` stays the document URL. | `html`, `dom`, `js` | `compatMode` for no doctype / `<!DOCTYPE html>` (tested); `doctype.publicId` for an HTML 4.01 Transitional doctype (tested); `el.innerHTML = '<p>a<table>'` in a no-quirks document gives a `p` sibling of the table (tested); `<base href="sub/"><script src="a.js">` loads `sub/a.js` (tested); `demo.html` PNG byte-identical | ✅ |
| **E91-M6** | **SVG-as-image sizing + replaced-element paint order**: an SVG image (`<img src=x.svg>`, CSS `background-image`, `list-style-image`, `content: url()`) without a `viewBox` but with `width` / `height` scales to the box as if it had `viewBox="0 0 width height"` (and keeps its intrinsic size when unscaled); an abs-pos / relative / floated replaced element (`<img>`, `<svg>`, `<canvas>`, `<video>`, form controls) gets its `Role` in `display.rs` `role()` like any element box, so `z-index` and positioned paint order apply. | `paint` (display.rs, raster.rs, image_store.rs) | an 80×80 `<img>` of a 144×144 viewBox-less SVG paints within its 80×80 box (tested); `<div style="position:relative"><img style="position:absolute;z-index:-1">` paints under the div's in-flow text and `z-index:1` over a later positioned sibling (tested); rust-lang.org's logo no longer covers the navigation; `demo.html` PNG byte-identical | ✅ |
| **E91-M7** | **Integration**: Hacker News, rust-lang.org and Wikipedia (local copies) before / after; example page `docs/examples/e91.html`; `docs/BENCH.md` re-measured; `docs/HANDOFF.md` updated. | `cli`, docs | covered by the milestone tests; `render` PNG byte-identical | ✅ |

## Found and fixed during M7

- **Subresource prefetch ignored `<base href>` for scripts**
  (`paint/src/lib.rs` `subresource_urls`): E90-M7 prefetched `<script src>`
  against the document URL because `starfish_js` resolved it that way; after
  M5 the js crate uses the base URL, so the prefetch fetched a URL nobody read
  and the script was fetched again. Scripts now prefetch against the base
  (`base_href_moves_resources_and_links_not_location` extended).
- **`data:image/svg+xml` images never loaded** (`paint/src/image_store.rs`
  `is_svg_url`): an image was treated as SVG only when its path ends in
  `.svg`, so a data-URL SVG went to the raster decoder and failed (inline SVG
  icons on many sites). `data:image/svg+xml` URLs now parse as SVG
  (`data_url_svg_parses`); an http(s) SVG without `.svg` in its path still does
  not (shortcut: sniff `Content-Type`).
- M2 also fixed column flex items whose horizontal padding was subtracted twice
  (`docs/examples/e90.html` headings' rules ended 48 px short of the content
  edge) — the only `docs/examples` render that changed (`e86` differs on every
  run: `crypto.randomUUID()`).
- Note on M3's repro: `<p><span><div style=position:absolute>` cannot keep the
  div in the `p` (the parser closes the `p` at `<div>`), so its test uses a
  `div` container.

## Results

| Page (local copy, width 1000) | Before Epic 91 | After |
|-------------------------------|----------------|-------|
| rust-lang.org | logo painted at 144 px over the navigation; "GET STARTED" spilling out of an 88 px button; version link wrapped | 80 px logo; full-width button; one-line version link; page 224 px shorter |
| Wikipedia "Web browser" | 800 ms / frame (width 800) | 381 ms / frame; header links at the content edge |
| Hacker News | 26.5 ms / frame | 22.1 ms / frame, pixels unchanged |

Found while integrating, left for Epic 92: a block's percentage `height`
never resolves (`<div style="height:300px"><div style="height:100%">` is
content-high — `calculate_block_height` treats every percentage as `auto`;
M2 resolves it for flex containers only); `<img>` and other replaced elements
paint no `border` / `padding` / `background`, and their padding / border take
no layout space.

## Test pages (not committed — external content)

Recipes for local copies are in `docs/HANDOFF.md` §4.3 and
`docs/ROADMAP-epic90.md` "Test pages". Read element boxes by appending
`<script>console.log(document.querySelector(SEL).getBoundingClientRect().top)</script>`
— `render` prints `[console] …` lines.

Profiling without `perf`: run `bench` under gdb as the parent (ptrace scope 1
forbids attaching), send the inferior `SIGUSR1` periodically with
`handle SIGUSR1 stop print nopass`, and `bt` at each stop.

## Non-goals (deferred)

- Text-decoration propagation into blocks split out of an inline
  (`<a><div>text` not underlined).
- Style sharing / incremental restyle (restyle only what `:hover` changed);
  this epic only makes a full restyle cheaper.
- Column `flex-wrap` with `max-height`; `flex-basis: content`.
- Bloom filters for descendant combinators.
