# Roadmap — Epic 129: `TestRendered`

Runs after Epic 128. WPT's harness (`tools/wptrunner/.../test-wait.js`)
waits for a `reftest-wait` (reftests) or `test-wait` (crashtests) page to
load and paint, then fires a bubbling `TestRendered` event at the root
element; the test changes the page in its handler and removes the class.
`starfish render --wpt` never fired it, so a change made in such a handler
was not drawn: the test showed its first state (Epic 127 found it with
`transform-3d-scales-different-x-y-dynamic-002`). 23 tests of the lists
listen for it; 8 failed at the E128-M3 commit (`91d54762a`).

## Where it stands

| List | Tests with `TestRendered` | Failing |
|---|---|---|
| reftest `css_css-contain` | 5 | 3 |
| reftest `css_css-transforms` | 2 | 2 |
| reftest `html`, `css_css-lists` | 2 | 2 |
| reftest `mathml` | 7 | 1 |
| reftest `css_css-overflow`, `css_css-ui` | 3 | 0 |
| crashtests | 4 | 0 |

## Design

- **M1** (`js/src/lib.rs`, `paint/src/lib.rs`, `cli/src/main.rs`): `render
  --wpt` turns on `set_test_rendered` (per thread, like the other hooks
  the paint crate sets). When the page has run to quiescence (load, timers,
  observers) and its root element has `reftest-wait` or `test-wait`, the
  session fires `TestRendered` (bubbling) at it and runs to quiescence
  again, so what the handler queues (timers, animation frames) runs before
  the shot. Pages outside WPT never get it.

## Milestones

| # | What | Files | Check | Status |
|---|---|---|---|---|
| **E129-M1** | Plan; `TestRendered` under `--wpt`. | `js/src/lib.rs`, `paint/src/lib.rs`, `cli/src/main.rs` | `transform-3d-scales-different-x-y-dynamic-002` | ✅ |
| **E129-M2** | Integration: every list against `tests/wpt/baseline/`; example; bench; HANDOFF. | docs | no loss | ✅ |

## Results (M2)

Every list against `tests/wpt/baseline/` (2026-12-22): no loss.
`css-contain` 155 → 158, `css-transforms` 330 → 332, `html` 383 → 384,
`css-lists` 36 → 37, `mathml` 93 → 94 reftests: the 8 that failed. Bench
the same (`docs/BENCH.md`); golden unchanged; example
`docs/examples/e129.html` (green under `render --wpt`, grey without).

## Found and fixed during the epic

- Nothing else.

## Left

- A wait class a test never clears is still not seen (WPT would time
  out); `render` paints what the page shows once it settles.
