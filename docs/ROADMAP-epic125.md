# Roadmap — Epic 125: `-webkit-box` and line clamping

Runs after Epic 124. `display: -webkit-box` was not parsed at all (a `div`
stayed a block), `-webkit-box-orient` was dropped, and
`-webkit-line-clamp` clamped any block, also one that is not a vertical
`-webkit-box` (CSS Overflow 4 §4.2 says it must not). The clamp counted only
the lines of the box's own inline content: a clamp through a child `div`
(the usual markup) did nothing. `css-overflow` passed 102 of 137 reftests at
`bf9746f66`, its `line-clamp/` directory 25 of 45.

## Where it stands

Measured at `bf9746f66` (after Epic 124):

| Group | Fail | What is wrong |
|---|---|---|
| `webkit-line-clamp-001`, `-002`, `-046` | 3 | clamps a block that is not a vertical `-webkit-box` |
| `-007`, `-010`, `-016`, `-025`, `-030`, `-031` and others | 9 | lines in child blocks are not counted |
| `-032` | 1 | no `…` on an empty last line |
| `-026` | 1 | `-webkit-box-orient: horizontal` set later still clamps |
| `-014`, `-015`, `-053`, `with-line-height`, `balance-009` | 5 | rtl, vertical writing, justify, Ahem `…`, `line-clamp: "string"` |

## Design

- **M1** (style): `display: -webkit-box` / `-webkit-inline-box` parse (a
  `webkit_box` flag over a flex `display`); `-webkit-box-orient` is stored;
  `-webkit-line-clamp` remembers it is the legacy one. At the end of the
  cascade a vertical `-webkit-box` with a clamp becomes a block container of
  its own (`flow-root` / `inline-block`), any other one a flexbox (a column
  when vertical). `ComputedStyle::clamp_lines()` is the clamp the layout
  uses. `getComputedStyle` gives `-webkit-box` and the orient back.
- **M2** (layout): after a clamping box lays out block children, walk its
  block flow (in-flow blocks, not floats or out-of-flow boxes) counting
  lines; the nth takes the `…`, every line and box after it is laid out but
  not painted (`ellipsis_hidden`), the boxes around it end below it. An
  out-of-flow box after the clamp point stays. A last line ending in an
  inline box, or empty, gets a `…` fragment of its own.

## Milestones

| # | What | Files | Check | Status |
|---|---|---|---|---|
| **E125-M1** | Plan; `-webkit-box`, `-webkit-box-orient`, legacy clamp only on a vertical box. | `style/src/{properties,cascade,computed,serialize}.rs` | `css-overflow` | ✅ |
| **E125-M2** | Clamp through block descendants; `…` after an inline box or on an empty line; out-of-flow boxes kept. | `layout/src/{inline,block,lib}.rs` | `line-clamp/` | ✅ |
| **E125-M3** | Integration: every list against `tests/wpt/baseline/`; example; bench; HANDOFF. | docs | no loss | ✅ |

## Results (M3)

Every list against `tests/wpt/baseline/` (2026-12-22): no loss.
`css_css-overflow` reftests 102 → 116 / 137 (`line-clamp/` 25 → 39 / 45),
`css_css-flexbox` 479 → 480 / 517. Bench the same (`docs/BENCH.md`);
golden unchanged; example `docs/examples/e125.html`.

## Found and fixed during the epic

- Hiding the lines after the clamp point hid an absolutely positioned box
  carried on one of them (`webkit-line-clamp-abspos-001`); the lines the
  inline pass drops now hand their out-of-flow boxes to the last kept one.
- The `E22-M3` unit test clamped a plain block; it now uses a vertical
  `-webkit-box`, as browsers require.

## Left

- `direction: rtl` (`-014`) and vertical writing modes (`-015`) do not place
  the `…` as browsers do.
- A clamped `text-align: justify` line is not justified (`-053`).
- `line-clamp: "<string>"` (`line-clamp-balance-009`) and the Ahem `…` width
  (`with-line-height`).
- Lines inside a nested flex / grid / table / flow-root box are not counted
  (`shortcut:` in `inline.rs`).
