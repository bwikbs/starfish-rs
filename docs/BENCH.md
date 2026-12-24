# Frame-time measurements

`starfish bench <url|path> [--frames N] [--width N]` — one full
style → layout → paint pass per `render`; the `mutate` rows (Epic 103) are
incremental frames — see "One mutation" at the end.

2026-12-09 (after Epic 92), release build, `--frames 20`, width 800, times in ms.
`interact` = toggle hover on the first hit box + re-render as the window shell
does: since E92-M4 a hover that changes no computed style keeps the previous
frame (style is recomputed and compared; layout and paint are skipped).

| Page | Size (px) | load | first render | render (median) | interact (median) |
|------|-----------|------|--------------|-----------------|-------------------|
| `docs/examples/demo.html` | 800×313 | 14.6 | 22.5 | 0.4 | 0.1 |
| `docs/examples/e79.html` | 800×332 | 12.2 | 19.3 | 0.6 | 0.1 |
| `docs/examples/e81.html` | 800×190 | 8.9 | 18.4 | 0.6 | 0.1 |
| `docs/examples/e82.html` | 800×1163 | 12.7 | 22.5 | 2.8 | 0.2 |
| `docs/examples/e88.html` | 800×918 | 10.5 | 85.9 | 0.9 | 0.2 |
| `docs/examples/e89.html` | 800×744 | 12.1 | 40.6 | 1.1 | 0.2 |
| `docs/examples/e90.html` | 800×600 | 12.1 | 40.2 | 1.3 | 0.1 |
| `docs/examples/e91.html` | 800×632 | 13.2 | 40.8 | 0.8 | 0.2 |
| `docs/examples/e92.html` | 800×553 | 12.3 | 52.6 | 1.3 | 0.2 |

Re-measured after Epic 92 (load average ≈ 2). `e88.html` has Chinese,
Japanese and Korean text: its first render finds and opens the installed CJK
faces (system font fallback, E87-M3; glyphs read on demand, E88-M4), later
frames reuse them. `e89.html` exercises shrink-to-fit floats / inline-blocks /
abs-pos boxes, blockified flex items, presentational hints, auto table column
sizing, and inline / cell `vertical-align`. `e90.html` has a sticky-footer
column flex, blocks inside links, an abs-pos checkbox and an opacity layer.
`e91.html` has percentage-width flex items, out-of-flow children of inline
elements, viewBox-less SVG images and a `z-index: -1` image. `e92.html` has
percentage heights, framed / round images and `background` shorthands with
position / size.

Epic 90 bounded the paint layers (E90-M6): a page of 60 `overflow: hidden`
boxes renders in 3.8 ms (was 100 ms).

Epic 91 indexed selector matching (E91-M4). Local copies of real pages
(`--frames 7`, run interleaved with the pre-Epic-91 binary, render median):

| Page (local copy) | Before Epic 91 | After |
|-------------------|----------------|-------|
| Wikipedia "Web browser" (800×8763) | 800 ms | 381 ms |
| rust-lang.org | 40.5 ms | 25.5 ms |
| Hacker News (800×1469) | 26.5 ms | 22.1 ms |

Wikipedia restyles every frame (its sheets use `:hover`); styling was ≈65 %
of its frame and is ≈21 % now — painting (tiny-skia) takes most of the rest (≈70 %).

Epic 92 bounded mask layers and shadow composites (E92-M6) and reuses the
frame when an interaction changes no style (E92-M4). Local copies, `--frames 7`,
interleaved with the pre-Epic-92 binary:

| Page (local copy) | render before → after | interact before → after |
|-------------------|-----------------------|-------------------------|
| Wikipedia "Web browser" | 376 → 118 ms | 375 → 97 ms |
| rust-lang.org (800×7117) | 25.5 → 25.1 ms | 25.9 → 1.2 ms |
| Hacker News (800×1469) | 22.0 → 22.1 ms | 22.1 → 2.1 ms |

Wikipedia's page grew from 8763 to 8925 px: `html, body { height: 100% }`
now resolves (E92-M2) and its floated footer icons are no longer cut off.

Epic 93 memoised each element's ancestor features for selector matching and
skips `::before` / `::after` styles with no `content` (E93-M3), and bounded
blend layers and shadow masks (E93-M5). Local copies, `--frames 7`, three
rounds interleaved with the pre-Epic-93 binary:

| Page (local copy) | render before → after | interact before → after |
|-------------------|-----------------------|-------------------------|
| Wikipedia "Web browser" | 121 → 80 ms | 98 → 59 ms |
| rust-lang.org | 25.3 → 25.7 ms (noise: 6 more rounds overlap) | 1.2 → 1.1 ms |
| Hacker News | 21.7 → 22.1 ms (noise, likewise) | 2.0 → 1.8 ms |
| `e82.html` | 2.9 → 2.9 ms | 0.2 → 0.2 ms |

A page of 50 `mix-blend-mode` boxes renders in 10 ms (was 158 ms), and one of
50 blurred `box-shadow` boxes in 18 ms (was ≈1.1 s).

Epic 94 cached rasterised glyphs, resolved faces and shape lookups across
frames (E94-M4), kept the pre-script transition styles and memoised `:has()`
(E94-M5). Local copies, `--frames 7`, three rounds interleaved with the
pre-Epic-94 binary:

| Page (local copy) | render before → after | interact before → after |
|-------------------|-----------------------|-------------------------|
| Wikipedia "Web browser" | 81 → 50 ms | 61 → 41 ms |
| rust-lang.org | 26.1 → 20.0 ms | 1.1 → 0.9 ms |
| Hacker News | 22.4 → 15.9 ms | 1.8 → 1.6 ms |
| `e82.html` | 3.0 → 2.5 ms | 0.2 → 0.1 ms |

Epic 95 restyles only what an interaction state change can reach (E95-M2:
`restyle_interaction` updates the kept frame's styles in place and compares
only the restyled elements). Local copies, `--frames 7`, three rounds
interleaved with the pre-Epic-95 binary:

| Page (local copy) | render before → after | interact before → after |
|-------------------|-----------------------|-------------------------|
| Wikipedia "Web browser" | 51 → 51 ms | 40 → 0.7 ms |
| rust-lang.org | 19.8 → 19.8 ms | 1.0 → 0.5 ms |
| Hacker News | 16.4 → 16.2 ms | 1.6 → 0.0 ms |
| `e82.html` | 2.3 → 2.3 ms | 0.1 → 0.0 ms |

Wikipedia's `load` grew from ≈0.9 s to ≈1.5 s: scripts inserted by scripts
now run (E95-M6), so MediaWiki fetches and runs its module batches (≈950 KB).

All nine examples fit a 60 fps frame (16.7 ms) with room to spare; Wikipedia
does not yet (style matching and glyph rasterisation are most of what is left).

Epic 96 shares computed styles between elements (E96-M4), borrows styles in
layout instead of cloning them (E96-M6), and rasterises only the visible band
in the window shell (E96-M3; `bench --height N` adds `viewport` = a full
frame rasterising the viewport ± half a screen, and `scroll` = re-rasterising
a band from the kept display list). Local copies, `--frames 7`, release,
interleaved with the pre-Epic-96 binary (load average 30–40, so the absolute
numbers are high; rounds 2–3 shown):

| Page (local copy) | render before → after | viewport (after) | interact before → after |
|-------------------|-----------------------|------------------|-------------------------|
| Wikipedia "Web browser" | 65–72 → 48–52 ms | 30–35 ms | 0.9–1.0 → 0.7 ms |
| rust-lang.org | 30–32 → 20–22 ms | 8–10 ms | 0.6–0.7 → 0.5–0.8 ms |
| Hacker News | 26 → 16–19 ms | 12–15 ms | 0.0 → 0.1 ms |
| `e82.html` | 3.0–3.4 → 2.5–3.2 ms | 2.1–2.6 ms | 0.0 → 0.0 ms |

Wikipedia's rasterisation alone is ≈85 % cheaper in the window (≈30 → 4.5 ms
per frame, E96-M3's own measurement); style, layout and display-list building
are now most of a frame. Peak RSS on Wikipedia fell 272 → 239 MB (E96-M4).

## One mutation (Epic 103)

`mutate paint` sets a colour on one element's `style` and renders as the
window shell does (`Page::render_changed_into`); `mutate layout` changes the
height of one block. Release build, local copies, `--frames 20`, median ms.
"Before" is E103-M1 (every mutation frame was a full frame); "after" is
E103-M6, measured 2026-12-11 with other builds running on the machine (load
average 11–15: the unchanged `render` row read ≈ 1.2× its M1 value).

| Page (local copy) | mutate paint before → after | mutate layout before → after |
|-------------------|-----------------------------|------------------------------|
| Wikipedia "Web browser" (800×8925, 4,064 elements) | 52.8 → 7.5 | 54.0 → 12.6 |
| rust-lang.org | 12.0 → 3.6 | 11.6 → 7.5 |
| Hacker News | 11.0 → 1.4 | 10.6 → 6.6 |

An earlier, quieter run of the same paint path read 5.9 / 2.9 / 1.2 ms. The
phases of a Wikipedia `mutate layout` frame (`STARFISH_FRAME_TIMES=1`): sync
0.8, style 2.6 (was 13 + 27), images 1.5, layout 1.6 (was 5.3), hit lists
1.8, display list 2.8, comparison 0.3, raster of the changed rows 1.2.

Hacker News and rust-lang.org are one table / one flex container: partial
layout reuses nothing there, so their `mutate layout` frames lay the page
out again. A background going from none to a colour is a reflow (the inline
pass asks whether an inline box has one), not a paint-only frame.

`STARFISH_CHECK_INCREMENTAL=1` renders every incremental step again from
scratch and panics on the first difference (styles, boxes, display list,
pixels, page info).

## Memory (Epic 104)

`bench <page> --frames 3 --memory`, release, width 800, MB. E104-M2,
2026-12-17. The first block is resident memory; the second is the largest
of what is held after the last frame (estimates of `Page::memory()`; what
they leave out, and the Boa heap they cannot see, in `docs/design/E104-M2.md`).

| | Wikipedia | rust-lang.org | Hacker News | `demo.html` | empty page |
|---|---:|---:|---:|---:|---:|
| after load | 116.5 | 51.1 | 37.1 | 18.8 | 18.4 |
| after the first render | 214.3 | 123.5 | 82.9 | 40.9 | 39.9 |
| **peak** | **280.2** | **210.3** | **97.8** | **43.5** | **40.5** |
| | | | | | |
| fonts: parsed faces | 54.1 | 47.6 | 37.8 | 19.6 | 19.6 |
| bench: frames it holds | 54.5 | 43.4 | 7.5 | 1.9 | 0.4 |
| js: memos, sheets, document | 13.9 | 3.7 | 0.6 | 0.0 | 0.0 |
| sheets | 3.7 | 3.5 | 0.2 | 0.0 | 0.0 |
| fonts: face data | 4.6 | 4.6 | 4.6 | 4.6 | 4.6 |
| style | 6.6 | 0.2 | 1.0 | 0.0 | 0.0 |
| layout | 3.2 | 0.5 | 1.0 | 0.0 | 0.0 |
| dom | 3.2 | 0.2 | 0.4 | 0.0 | 0.0 |
| total of all entries | 147.7 | 104.1 | 53.6 | 26.2 | 24.6 |

After the epic (E104-M6, 2026-12-17, same machine, pages and command; M3:
glyphs on demand, caches that evict; M4: layers that take only what is drawn):

| | Wikipedia | rust-lang.org | Hacker News | `demo.html` | empty page |
|---|---:|---:|---:|---:|---:|
| after load | 103.4 | 42.9 | 29.6 | 11.1 | 10.7 |
| after the first render | 142.7 | 67.9 | 39.2 | 14.8 | 12.7 |
| **peak** | **188.3** | **95.9** | **50.2** | **17.2** | **13.0** |
| peak, before → after | −33 % | −54 % | −49 % | −60 % | −68 % |
| | | | | | |
| bench: frames it holds | 54.5 | 43.4 | 7.5 | 1.9 | 0.1 |
| js: sheets, document | 5.6 | 3.7 | 0.6 | 0.0 | 0.0 |
| sheets | 3.7 | 3.5 | 0.2 | 0.0 | 0.0 |
| fonts | 0.8 | 0.3 | 0.2 | 0.0 | 0.0 |
| style | 6.6 | 0.2 | 1.0 | 0.0 | 0.0 |
| layout | 3.2 | 0.5 | 1.0 | 0.0 | 0.0 |
| dom | 3.2 | 0.2 | 0.4 | 0.0 | 0.0 |
| total of all entries | 80.6 | 51.9 | 11.1 | 2.0 | 0.1 |

Time against E104-M2, `bench` medians: the first render is 35–45 ms shorter on
the three sites (no face is parsed whole); mutation frames on rust-lang.org 9.5
→ 2.2 (paint) and 12.2 → 5.5 ms (layout); `render` of the whole Wikipedia page
40 → 47 ms (page faults, `docs/design/E104-M4.md`); the rest is within noise.

## Form control state (Epic 114)

2026-12-21, release, `bench --frames 2` `load`, three runs interleaved with
the binary before the epic (`d46a24609`), ms. Option selectedness is kept
by the spec's algorithms as options are inserted (E114-M2); M5 made the
parser's appends cheap again.

| Page (generated) | before | after M2 | after M5 |
|---|---|---|---|
| two 1,000-option selects, 200 radios | 11.1–14.8 | 14.6–19.4 | 10.4–12.5 |
| one 5,000-option select | 14.4–14.9 | 83.2–88.0 | 13.1–15.9 |

`render` / `interact` of `demo.html`, `e90.html`, `e101.html` and the forms
page are the same before and after.

## First letter and first line (Epic 115)

2026-12-21, release, `bench --frames 10`, three runs interleaved with the
binary before the epic (`747ef5e7d`), median ms. The generated pages: 500
paragraphs of three lines, with `p::first-line { font-weight: bold; color:
green } p::first-letter { font-size: 2em }` or without.

| Page | render before | render after | mutate layout before | after |
|---|---|---|---|---|
| 500 paragraphs, `::first-line` + `::first-letter` | 44.5–45.8 | 52.9–53.9 | 18.3–18.5 | 24.3–25.0 |
| 500 paragraphs, plain | 43.9–45.3 | 45.2–45.6 | 16.9–17.3 | 17.1–17.4 |

The cost on the first page is the second line-breaking pass of each first
line and the first-line styles; a mutation's restyle there is 0.1 → 0.2 ms
(1.3 before M5 redid only the hosts around the restyled nodes). `demo.html`,
`e90.html` unchanged; `e101.html` render 1.0 → 1.2 ms from E115-M4 on, all
of it raster (0.71 → 0.80 ms) on a byte-identical picture: M4 changed no
paint code, taken as the build's code placement.

## Widget appearance (Epic 116)

2026-12-21, release, `bench --frames 10`, three runs interleaved with the
binary before the epic (`b59a0e118`), median ms.

| Page (generated) | render before | render after | mutate layout before | after |
|---|---|---|---|---|
| 400 rows: progress, meter, select, search, checkbox with an author background | 48.7–51.0 | 46.7–50.3 | 11.6–13.7 | 11.6–13.9 |
| a 1,500-line `text-overflow: ellipsis` block | 156.0–163.7 | 138.0–144.2 | 40.4–46.1 | 37.9–41.0 |

The second page draws less: the text past each ellipsis is kept for
geometry but not painted (E116-M3). Golden unchanged.

## SVG DOM and SMIL from script (Epic 117)

2026-12-21, release, `bench --frames 10`, three runs interleaved with the
binary before the epic (`683668339`), ms (the range of the three).

| Page (generated) | load before | load after | render before | after |
|---|---|---|---|---|
| one `<script>` and a paragraph | 69.8–80.7 | 76.4–78.5 | 0.0 | 0.0 |
| 300 scripts each declaring a `const`, then 300,000 reads of `Math` / `document` | 160.5–166.4 | 159.5–169.2 | 0.2 | 0.2–0.3 |
| 300 SMIL-animated `<rect>`s, no script | 10.8–13.4 | 9.5–12.1 | 2.6 | 2.5–2.8 |

Before E117-M5 the first page loaded in 89–92 ms (the whole SVG DOM shim
evaluated in every realm, now only once a script meets an SVG element or
type) and the second in 760 ms (each global object name looked in the
realm's global scope first, now only when a later script added to it).
Golden unchanged.

## White space and line breaking (Epic 118)

2026-12-21, release, `bench --frames 10`, three runs interleaved with the
binary before the epic (`3e5d3785b`), ms (the range of the three).

| Page (generated) | render before | render after | mutate layout before | after |
|---|---|---|---|---|
| 1,500 lines of code in a 420 px `pre-wrap` block | 48.8–49.2 | 47.9–50.3 | 19.0–19.8 | 19.6–20.8 |
| 30,000 characters of Japanese, `line-break: normal` | 69.5–70.7 | 73.0–74.1 | 35.7–37.1 | 38.3–40.6 |
| the same, `line-break: strict` | 70.2–71.2 | 71.3–72.4 | 35.8–36.9 | 34.3–37.1 |
| 1,500 URLs in a 300 px `word-break: break-all` block | 311.9–325.5 | 218.4–228.2 | 244.6–250.4 | 184.4–197.5 |

`normal` lets small kana and `ー` start a line now (E118-M5): more units
to place. `break-all` no longer splits before `.` and `/`, and a piece that
fits is not split again (E118-M4). Golden unchanged.

## `aspect-ratio` (Epic 119)

2026-12-21, release, `bench --frames 10`, three runs interleaved with the
binary before the epic (`7afb36189`), ms (the range of the three).

| Page | render before | render after | mutate layout before | after |
|---|---|---|---|---|
| a 4-column grid of 1,500 cards, each a 16 / 9 thumbnail and a caption (generated) | 111.9–115.3 | 106.9–113.7 | 40.3–42.6 | 41.2–42.4 |
| 1,500 wrapping flex items `height: 40px; aspect-ratio: 1…3` (generated) | 6.4–6.7 | 14.2–14.8 | 4.1–4.3 | 4.0–4.2 |
| `docs/examples/demo.html` | 0.3–0.5 | 0.3 | 0.3 | 0.3 |

Before the epic the flex items were 0 wide, all on one line (a page 364
px high); they are now as wide as their ratio makes them and the page is
7,360 px high: the render time is raster of 20 times the page. Golden
unchanged.

## Six areas at once (Epic 133–138)

2026-12-22, release, `bench --frames 10`, median render, three runs
interleaved with the binary before the epics (`acc15058f`), ms, while a
test run used 6 of the 22 cores. The first three are pages made for this
(not in the tree): 300 floats beside text and `overflow: hidden` boxes;
1600 rules with `:not()`, `:is()`, `>` over 1500 blocks; an SVG of 3000
stroked circles and 3000 lines.

| Page | before | after |
|---|---|---|
| 300 floats | 113–133 | 115–119 |
| 1600 rules | 222–240 | 218–239 |
| 6000 SVG shapes | 20–21 | 41–44 |
| `docs/examples/e133.html` … `e136.html` | 0.7–1.3 | 0.7–2.4 |
| `docs/examples/e137.html` | 1.9–2.0 | 5.3–10.3 |
| `docs/examples/e138.html` | 31 | 38–46 |

Floats and selectors cost what they did. SVG costs about 3 µs more a shape:
its properties come from the cascade now, and a stroked circle is drawn as
the path of arcs it stands for. The examples of Epics 137 and 138 show things
that were not drawn before. Golden unchanged.

## Inline tables, static positions (Epic 131, 132)

2026-12-22, release, `bench --frames 20`, three runs interleaved with the
binary before the two epics (`93da5f51f`), first render, ms, while a test
run used 6 of the 22 cores.

| Page | before | after |
|---|---|---|
| `docs/examples/e131.html` | 2.1–3.6 | 2.2–3.7 |
| `docs/examples/e132.html` | 3.3–5.2 | 2.8–5.6 |
| `docs/examples/demo.html` | 2.0–3.4 | 1.9–2.1 |

The same within the noise; golden unchanged.

## Body margin attributes (Epic 130)

2026-12-22, release, `bench`, three runs interleaved with the binary before
the epic (`f693152a9`), ms. Four presentational hints more on each `<body>`.

| Page | first render before | after |
|---|---|---|
| `docs/examples/e130.html` (four frames) | 28.7–31.5 | 27.3–30.3 |
| `docs/examples/demo.html` (`--frames 20`) | 2.0–2.1 | 1.9–3.4 |

The same within the noise; golden unchanged.

## TestRendered (Epic 129)

2026-12-22, release, `bench`, interleaved with the binary before the epic
(`91d54762a`), ms. Only `render --wpt` fires the event; a page outside the
harness runs as before.

| Page | first render before | after |
|---|---|---|
| `docs/examples/e129.html` (`reftest-wait`, a handler) | 1.3–1.4 | 1.4–1.5 |
| `docs/examples/demo.html` (`--frames 20`, four runs) | 2.1–3.4 | 2.0–3.4 |

The same within the noise of a busy machine; golden unchanged.

## Colour spaces (Epic 128)

2026-12-22, release, `bench --frames 10`, three runs interleaved with the
binary before the epic (`e80174cc8`), ms.

| Page | first render before | after |
|---|---|---|
| 2,000 rules of `color(a98-rgb | prophoto-rgb | rec2020 | display-p3 …)`, `lab()`, `oklch()`, `color-mix()` backgrounds and borders over 2,000 paragraphs (generated) | 89.8–93.2 | 89.9–94.4 |
| `docs/examples/demo.html` | 2.1–2.2 | 2.0–2.1 |

The same; golden unchanged.

## var() substitution (Epic 127)

2026-12-22, release, `bench --frames 10`, three runs interleaved with the
binary before the epic (`edab6b692`), ms.

| Page | first render before | after |
|---|---|---|
| 3,000 paragraphs, one rule of 11 `var()`s (in `calc()`, shorthands, fallbacks) over 40 custom properties (generated) | 119.1–126.5 | 118.8–120.6 |
| `docs/examples/demo.html` | 2.1–3.5 | 2.1–2.3 |

The same; golden unchanged.

## CSS tokenizer (Epic 126)

2026-12-22, release, `bench --frames 10`, three runs interleaved with the
binary before the epic (`22bb6cd2c`), ms.

| Page | first render before | after |
|---|---|---|
| 2,000 rules `.eN { color; background: url(…) }` over 1,000 paragraphs (generated, ASCII names) | 54.5–57.5 | 55.3–56.5 |
| the same with `.éN` (non-ASCII names: they match now) | 46.0–48.0 | 53.9–56.0 |
| `docs/examples/demo.html` | 1.9–2.2 | 1.9–2.1 |

The same for the same work; with non-ASCII names the rules now match and
are applied (before, none did). Golden unchanged.

## Line clamping (Epic 125)

2026-12-22, release, `bench --frames 10`, three runs interleaved with the
binary before the epic (`bf9746f66`), ms.

| Page | first render before | after |
|---|---|---|
| 500 cards, each a vertical `-webkit-box` clamped to 3 lines through a child `div` (generated) | 117.2–129.6 | 116.0–117.5 |
| `docs/examples/demo.html` | 2.1–2.2 | 1.9–2.0 |

The same: the clamp is one walk of the clamped box after its layout
(before, the page laid out every line unclamped). Golden unchanged.

## Web Storage (Epic 124)

2026-12-22, release, `bench --frames 10`, three runs interleaved with the
binary before the epic (`7be8583a9`), ms.

| Page | first render before | after |
|---|---|---|
| 1,000 paragraphs; a script sets and reads 2,000 `localStorage` items and sets 500 as named properties (generated) | 41.7–43.0 | 40.2–42.4 |
| `docs/examples/demo.html` | 1.8–2.2 | 2.0–2.9 |

The same: `localStorage` is a proxy over the same Rust store. Golden
unchanged.

## DOM collections and traversal (Epic 123)

2026-12-22, release, `bench --frames 10`, three runs interleaved with the
binary before the epic (`04bd6d4d8`), ms.

| Page | first render before | after | mutate paint before | after |
|---|---|---|---|---|
| 4,000 elements; a script reads `getElementsByTagName('*')` three times by index, sets `title` through `getElementsByClassName()`, and walks a `TreeWalker` over the body (generated) | 73.5–75.9 | 72.6–76.1 | 3.3–3.6 | 3.3–3.6 |
| `docs/examples/demo.html` (five runs) | 1.9–3.4 | 2.0–3.5 | – | – |

The same: a live collection reads its list again only after the document
changed. Golden unchanged.

## Box property values (Epic 122)

2026-12-22, release, `bench --frames 10`, three runs interleaved with the
binary of `30164a78a` (E121-M3; M4 changed only `@supports`), ms (the
medians of the three runs).

| Page | first render before | after | mutate paint before | after |
|---|---|---|---|---|
| 1,500 elements with logical paddings, borders and sizes, `calc()` below 0 (generated) | 71.0–79.4 | 72.9–77.9 | 4.7–4.8 | 4.0–4.8 |
| `docs/examples/demo.html` | 1.9–2.1 | 1.9–2.0 | – | – |

The same. Golden unchanged.

## Conditional rules (Epic 121)

2026-12-21, release, `bench --frames 10`, three runs interleaved with the
binary before the epic (`82683434e`), ms (the medians of the three runs).

| Page | first render before | after | mutate paint before | after |
|---|---|---|---|---|
| 1,500 elements, 4,500 rules of which 3,000 in `@supports` (1,500 inside `@media`) (generated) | 81.7–82.5 | 84.3–87.5 | 8.7–10.4 | 9.0–9.5 |
| `docs/examples/demo.html` | 2.0–2.2 | 2.0–3.2 | – | – |

The 3,000 conditional rules now apply (before, `@supports (margin: 0)`
was false and the nested blocks were dropped); a first build that looked
each `@supports` declaration up again on every restyle made mutate paint
15 ms, so the answers are remembered. Golden unchanged.

## Counters and generated content (Epic 120)

2026-12-21, release, `bench --frames 10`, three runs interleaved with the
binary before the epic (`c8566bdd8`), ms (the medians of the three runs).

| Page | render before | render after | mutate layout before | after |
|---|---|---|---|---|
| 60 sections × 40 nested list items, `counters(i, ".", lower-roman)` and `counter(s, upper-armenian)` in `::before` (generated) | 82.3–87.0 | 85.1–89.0 | 53.7–67.0 | 54.9–56.1 |
| 400 paragraphs 300 px wide, a fifth of the words in `white-space: nowrap` spans (generated) | 119.0–122.9 | 118.4–121.3 | 88.8–93.9 | 52.5–55.6 |
| `docs/examples/demo.html` | 0.3 | 0.3–0.5 | 0.3 | 0.3 |

Counters cost the same. The `nowrap` spans no longer break over lines;
the line breaker finds fewer break points, which is where the mutate
layout time went. Golden unchanged.

## Build sizes (Epic 104)

E173-M3 (2026-12-25): the default build is 37.7 MB, 34.4 stripped; without `lto` it had grown to 52.4 and 43.9.

`cargo build --release -p starfish-cli`, x86-64 Linux, rustc 1.95, MB (10⁶
bytes). E104-M5, 2026-12-17. What each feature leaves out: `docs/design/E104-M5.md`.

| Build | as built | stripped | against default |
|---|---:|---:|---:|
| default | 32.76 | 27.55 |  |
| minimal (`--no-default-features`) | 17.06 | 15.03 | -12.52 |
| without `js` | 17.28 | 15.22 | -12.34 |
| without `websocket` | 32.17 | 27.06 | -0.49 |
| without `workers` | 32.49 | 27.31 | -0.25 |
| without `canvas` | 32.54 | 27.36 | -0.20 |
| without `svg-filters` | 32.65 | 27.45 | -0.11 |
| without `web-fonts` | 32.75 | 27.55 | -0.01 |
