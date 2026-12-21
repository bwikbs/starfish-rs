# Roadmap — Epic 130: body margin attributes

Runs after Epic 129. HTML §15.3.3 maps the `<body>` attributes
`marginwidth`, `marginheight`, `leftmargin`, `rightmargin`, `topmargin`
and `bottommargin` to its margins, and an `<iframe>`'s `marginwidth` /
`marginheight` to the margins of the body of the document inside it (when
the body has none of its own). None of them did anything:
`html/rendering/non-replaced-elements/the-page/body-margin-*` failed 12
of 16 in the `html` reftest list at the E129-M2 commit (`f693152a9`).

## Where it stands

| Tests | Fail | What is wrong |
|---|---|---|
| `body-margin-1a`, `-1b`, `-2a`, `-2b` | 4 | `<body marginwidth>` / `marginheight` ignored |
| `body-margin-1e`, `-1f`, `-2e`, `-2f` | 4 | `<iframe marginwidth>` / `marginheight` not passed to the frame's body |
| `body-margin-2c`, `-2d` | 2 | `<body topmargin bottommargin>` ignored |
| `body-margin-1c`, `-1d` | 2 | `<body leftmargin>` alone, expected to set the right margin too (the spec maps it to the left only) |

## Design

- **M1** (`dom/src/lib.rs`, `style/src/hints.rs`, `paint/src/{lib,frames}.rs`,
  `js/src/frames.rs`): a document keeps the `marginwidth` /
  `marginheight` of the `<iframe>` it was loaded in (set where a frame's
  document is parsed, on the paint side and on the script side). The body's
  presentational hints give each side the first present of: its
  `marginwidth` / `marginheight`, its side attribute, the frame's. A
  present attribute that does not parse as a non-negative integer gives no
  hint (as the spec reads: presence, then the parse).

## Milestones

| # | What | Files | Check | Status |
|---|---|---|---|---|
| **E130-M1** | Plan; body margin attributes and the frame's. | `hints.rs`, `dom/src/lib.rs`, `frames.rs` ×2, `paint/src/lib.rs` | `body-margin-*` | ✅ |
| **E130-M2** | Integration: every list against `tests/wpt/baseline/`; example; bench; HANDOFF. | docs | no loss | ✅ |

## Results (M2)

- Every list run (`docs/WPT.md`, Epic 130): `html` reftests 384 → 394 / 471,
  nothing else changed, no loss.
- `docs/examples/e130.html`: four frames, each body's text where its green
  guide starts. The other examples render as before (e86 differs by its
  random UUID); golden unchanged; `STARFISH_CHECK_INCREMENTAL=1` clean on
  every example; a window opens and stays up.
- Bench (`docs/BENCH.md`, Epic 130): the same within the noise.

## Found and fixed during the epic

- A `Document` built in one place had to list the new field in its
  exhaustive pattern; done (M1).

## Left

- `body-margin-1c` / `-1d` expect `leftmargin` to set the right margin as
  well (what browsers do, not what the spec says): not followed.
