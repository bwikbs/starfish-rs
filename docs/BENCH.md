# Frame-time measurements

`starfish bench <url|path> [--frames N] [--width N]` — one full
style → layout → paint pass per `render` (nothing is incremental yet).

2026-12-04, release build, `--frames 20`, width 800, times in ms.
`interact` = toggle hover + render.

| Page | Size (px) | load | first render | render (median) | interact (median) |
|------|-----------|------|--------------|-----------------|-------------------|
| `docs/examples/demo.html` | 800×313 | 9.7 | 21.8 | 0.4 | 0.4 |
| `docs/examples/e79.html` | 800×332 | 11.4 | 22.3 | 0.7 | 0.7 |
| `docs/examples/e81.html` | 800×190 | 10.4 | 21.1 | 0.7 | 0.7 |
| `docs/examples/e82.html` | 800×1163 | 14.7 | 27.2 | 3.6 | 3.4 |
| `docs/examples/e88.html` | 800×918 | 9.9 | 93.9 | 1.3 | 1.2 |
| `docs/examples/e89.html` | 800×744 | 9.3 | 42.7 | 1.5 | 1.4 |
| `docs/examples/e90.html` | 800×600 | 11.4 | 43.4 | 1.6 | 1.4 |

Re-measured after Epic 90 (load average ≈ 6; run interleaved with the
pre-Epic-90 binary, `e82` / `e88` / `e89` measure the same — the small rises
above are noise). `e88.html` has Chinese, Japanese and Korean
text: its first render finds and opens the installed CJK faces (system font
fallback, E87-M3; glyphs read on demand, E88-M4), later frames reuse them.
`e89.html` exercises shrink-to-fit floats / inline-blocks / abs-pos boxes,
blockified flex items, presentational hints, auto table column sizing, and
inline / cell `vertical-align`. `e90.html` has a sticky-footer column flex,
blocks inside links, an abs-pos checkbox and an opacity layer.

Epic 90 bounded the paint layers (E90-M6): a page of 60 `overflow: hidden`
boxes renders in 3.8 ms (was 100 ms), a local copy of the Hacker News front
page in 30 ms (was 53 ms).

All seven fit a 60 fps frame (16.7 ms) with room to spare; these are small
pages, so the numbers say nothing yet about large documents.
