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
| **E125-M3** | Integration: every list against `tests/wpt/baseline/`; example; bench; HANDOFF. | docs | no loss | |
