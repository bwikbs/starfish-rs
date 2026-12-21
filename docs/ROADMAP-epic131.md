# Roadmap — Epic 131: anonymous inline tables

Runs after Epic 130. CSS 2.1 §17.2.1 wraps table parts that have no table
(a `display: table-cell` among ordinary boxes) in an anonymous table, and
rule 3 makes it an `inline-table` when its parent is an inline box. The
fixup (E108-M7) always made a block-level `table`, so cells inside a
`<span>` broke its line in three: `a`, the cells, `d`.
`css/CSS2/tables/table-anonymous-objects-*` failed 15 at the E130-M2
commit.

## Where it stands

| Tests | Fail | What is wrong |
|---|---|---|
| `table-anonymous-objects-177`…`-180`, `-189`…`-196`, `-205`, `-206`, `-213` | 15 | cells in an inline box: a block table instead of an inline-table |

## Design

- **M1** (`layout/src/boxtree.rs`): in `fix_tables`, when the parent is an
  inline box the wrapper of a run of table parts is an `InlineBlock` box
  whose part is `InlineTable` (how an element's `inline-table` is built),
  so it sits on the line; inside it the rows and cells are fixed up as
  before.

## Milestones

| # | What | Files | Check | Status |
|---|---|---|---|---|
| **E131-M1** | Plan; an inline-table around parts in an inline box. | `boxtree.rs` | `table-anonymous-objects-*` | ✅ |
| **E131-M2** | Integration: every list against `tests/wpt/baseline/`; example; bench; HANDOFF. | docs | no loss | ✅ |

## Results (M2)

- `css_CSS2` reftests 2766 → 2781 / 2936, the 15 above; no loss
  (`docs/WPT.md`, Epic 131, 132).
- `docs/examples/e131.html`; golden unchanged, the other examples render as
  before; `STARFISH_CHECK_INCREMENTAL=1` clean on every example; a window
  opens and stays up. Bench (`docs/BENCH.md`): the same within the noise.

## Found and fixed during the epic

- The wrapper borrows the style of the inline box around it, so the line
  took the baseline of its last row, like an inline-block's; an
  inline-table's is that of its first row (M2, found with the example).
