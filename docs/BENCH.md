# Frame-time measurements

`starfish bench <url|path> [--frames N] [--width N]` — one full
style → layout → paint pass per `render` (nothing is incremental yet).

2026-12-04, release build, `--frames 20`, width 800, times in ms.
`interact` = toggle hover + render.

| Page | Size (px) | load | first render | render (median) | interact (median) |
|------|-----------|------|--------------|-----------------|-------------------|
| `docs/examples/demo.html` | 800×313 | 9.2 | 21.3 | 0.4 | 0.4 |
| `docs/examples/e79.html` | 800×328 | 9.1 | 22.9 | 1.3 | 1.3 |
| `docs/examples/e81.html` | 800×182 | 9.7 | 22.8 | 2.5 | 2.4 |
| `docs/examples/e82.html` | 800×1163 | 9.0 | 26.6 | 5.2 | 5.2 |

All four fit a 60 fps frame (16.7 ms) with room to spare; these are small
pages, so the numbers say nothing yet about large documents.
