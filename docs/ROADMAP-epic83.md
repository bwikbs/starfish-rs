# Roadmap — Epic 83: caret, `visibility`, and frame-time measurement

Typing works but nothing shows where text goes (no caret); `visibility: hidden`
is not implemented at all (hidden boxes paint and hit-test); and nobody has
measured how long a frame of the full style → layout → paint pipeline takes.

Planned for concurrent implementation: M1 is the shared interface (landed
first); M2 (`paint` caret geometry), M3 (`style` + `paint` visibility) and M4
(`cli` caret drawing + bench command) run in parallel; M5 integrates.

| Milestone | Scope | Crates | Done-when | Status |
|-----------|-------|--------|-----------|--------|
| **E83-M1** | **Interface**: `PageInfo::caret: Option<Rect>` (always `None` for now). | `paint` | compiles; existing tests unchanged | ✅ |
| **E83-M2** | **Caret geometry**: `PageInfo::caret` = a 1px-wide rect at the end of the focused text control's value (single-line inputs, last line of a textarea; at the content-box start when empty), using the control's font metrics and the same hit-test mapping (scroll / transform / clip). | `paint` | the caret x grows as text is inserted and resets when it is deleted (tested) | ⬜ |
| **E83-M3** | **`visibility`**: parse + inherit `visibility: visible | hidden | collapse`; hidden boxes paint nothing (but keep their layout space, and a `visible` descendant still paints) and are skipped by hit-testing / link collection / focus traversal rects. | `style`, `paint` | a hidden box leaves a blank hole of the same size; its visible child still shows; byte-identical for pages without `visibility` (tested) | ⬜ |
| **E83-M4** | **Shell caret + bench**: the shell draws a blinking caret from `PageInfo::caret` (frame-clock driven, restarting on edits); `starfish bench <url|path> [--frames N] [--width N]` reports load and per-render timings (min / median / max). | `cli` | caret blink covered by a mock-`Doc` shell test; bench prints timings for an example page | ⬜ |
| **E83-M5** | **Integration**: real-`Page` shell test for the caret following typed text; record bench numbers for the example pages in `docs/`. | `cli`, docs | covered by shell tests; numbers recorded | ⬜ |

## Non-goals (deferred)

- Moving the caret (arrows / click-to-place), selection, clipboard.
- Incremental layout/paint — this epic only measures.
- `visibility` on table rows/columns (`collapse` behaves like `hidden`).
