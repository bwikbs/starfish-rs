# Frame-time measurements

`starfish bench <url|path> [--frames N] [--width N]` — one full
style → layout → paint pass per `render` (nothing is incremental yet).

2026-12-04, release build, `--frames 20`, width 800, times in ms.
`interact` = toggle hover + render.

| Page | Size (px) | load | first render | render (median) | interact (median) |
|------|-----------|------|--------------|-----------------|-------------------|
| `docs/examples/demo.html` | 800×313 | 8.8 | 21.4 | 0.4 | 0.4 |
| `docs/examples/e79.html` | 800×332 | 9.9 | 20.9 | 1.4 | 1.4 |
| `docs/examples/e81.html` | 800×190 | 10.0 | 21.9 | 2.6 | 2.5 |
| `docs/examples/e82.html` | 800×1163 | 9.7 | 25.9 | 5.4 | 5.7 |
| `docs/examples/e88.html` | 800×918 | 10.2 | 91.7 | 1.2 | 1.1 |

Re-measured after Epic 88. `e88.html` has Chinese, Japanese and Korean
text: its first render finds and opens the installed CJK faces (system font
fallback, E87-M3; glyphs read on demand, E88-M4), later frames reuse them.

All five fit a 60 fps frame (16.7 ms) with room to spare; these are small
pages, so the numbers say nothing yet about large documents.
