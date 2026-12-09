# Frame-time measurements

`starfish bench <url|path> [--frames N] [--width N]` — one full
style → layout → paint pass per `render` (nothing is incremental yet).

2026-12-09, release build, `--frames 20`, width 800, times in ms.
`interact` = toggle hover + render.

| Page | Size (px) | load | first render | render (median) | interact (median) |
|------|-----------|------|--------------|-----------------|-------------------|
| `docs/examples/demo.html` | 800×313 | 13.5 | 20.4 | 0.4 | 0.4 |
| `docs/examples/e79.html` | 800×332 | 10.0 | 19.3 | 0.7 | 0.6 |
| `docs/examples/e81.html` | 800×190 | 9.5 | 19.7 | 0.6 | 0.6 |
| `docs/examples/e82.html` | 800×1163 | 10.4 | 23.3 | 2.9 | 2.9 |
| `docs/examples/e88.html` | 800×918 | 12.4 | 85.1 | 1.0 | 1.0 |
| `docs/examples/e89.html` | 800×744 | 12.2 | 40.9 | 1.1 | 1.1 |
| `docs/examples/e90.html` | 800×600 | 12.0 | 38.5 | 1.2 | 1.2 |
| `docs/examples/e91.html` | 800×630 | 12.8 | 41.4 | 0.8 | 0.8 |

Re-measured after Epic 91 (load average ≈ 1.5). `e88.html` has Chinese,
Japanese and Korean text: its first render finds and opens the installed CJK
faces (system font fallback, E87-M3; glyphs read on demand, E88-M4), later
frames reuse them. `e89.html` exercises shrink-to-fit floats / inline-blocks /
abs-pos boxes, blockified flex items, presentational hints, auto table column
sizing, and inline / cell `vertical-align`. `e90.html` has a sticky-footer
column flex, blocks inside links, an abs-pos checkbox and an opacity layer.
`e91.html` has percentage-width flex items, out-of-flow children of inline
elements, viewBox-less SVG images and a `z-index: -1` image.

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

All eight examples fit a 60 fps frame (16.7 ms) with room to spare; large
real pages (Wikipedia) do not yet.
