# Frame-time measurements

`starfish bench <url|path> [--frames N] [--width N]` — one full
style → layout → paint pass per `render` (nothing is incremental yet).

2026-12-04, release build, `--frames 20`, width 800, times in ms.
`interact` = toggle hover + render.

| Page | Size (px) | load | first render | render (median) | interact (median) |
|------|-----------|------|--------------|-----------------|-------------------|
| `docs/examples/demo.html` | 800×313 | 11.0 | 21.0 | 0.4 | 0.4 |
| `docs/examples/e79.html` | 800×332 | 8.5 | 24.9 | 0.7 | 0.7 |
| `docs/examples/e81.html` | 800×190 | 12.9 | 20.2 | 0.8 | 0.8 |
| `docs/examples/e82.html` | 800×1163 | 12.7 | 23.0 | 3.2 | 3.1 |
| `docs/examples/e88.html` | 800×918 | 10.8 | 86.1 | 1.0 | 1.0 |
| `docs/examples/e89.html` | 800×744 | 9.3 | 40.4 | 1.3 | 1.3 |

Re-measured after Epic 89. `e88.html` has Chinese, Japanese and Korean
text: its first render finds and opens the installed CJK faces (system font
fallback, E87-M3; glyphs read on demand, E88-M4), later frames reuse them.
`e89.html` exercises shrink-to-fit floats / inline-blocks / abs-pos boxes,
blockified flex items, presentational hints, auto table column sizing, and
inline / cell `vertical-align`.

All six fit a 60 fps frame (16.7 ms) with room to spare; these are small
pages, so the numbers say nothing yet about large documents.
