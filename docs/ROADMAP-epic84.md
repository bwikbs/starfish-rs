# Roadmap — Epic 84: editing fidelity (caret movement, multi-line textarea, CSS-wide keywords)

The caret is stuck at the end of the value; a textarea paints its value on one
line; and the cascade ignores `inherit` / `unset` / `revert` entirely.

Planned for concurrent implementation: M1 is the shared interface (landed
first); M2 (`paint` lib), M3 (`style`), M4 (`layout` + `paint` display) and M5
(`cli`, mock `Doc`) touch disjoint files and run in parallel; M6 integrates.

| Milestone | Scope | Crates | Done-when | Status |
|-----------|-------|--------|-----------|--------|
| **E84-M1** | **Interface**: `CaretMove`, `Page::move_caret` / `place_caret` / `delete_forward` (stubs). | `paint` | compiles; existing tests unchanged | ✅ |
| **E84-M2** | **Caret model**: per-control caret offset; `insert_text` / `delete_backward` / `delete_forward` edit at it; `move_caret`, `place_caret` (nearest character boundary to a point); `PageInfo::caret` drawn at the offset. | `paint` (`lib.rs`) | typing in the middle of a value inserts there; the caret rect follows moves (tested) | ⬜ |
| **E84-M3** | **CSS-wide keywords**: `inherit`, `unset`, `initial`, `revert` (as `unset`) for every property, longhand and shorthand, at cascade time. | `style` | `color: inherit` on a child of a non-inherited-by-rule parent, `border: inherit`, `unset` on inherited vs non-inherited properties (tested); byte-identical for pages without them | ⬜ |
| **E84-M4** | **Multi-line textarea**: the value is painted on wrapped lines (explicit newlines + soft wraps at the content width, `white-space: pre-wrap`), clipped to the box; a shared `textarea_lines` helper exposes the line breaks. | `layout`, `paint` (`display.rs`) | `a\nb` paints two lines; a long line wraps; single-line inputs unchanged (tested) | ✅ |
| **E84-M5** | **Shell editing keys**: Left / Right / Home / End move the caret in a focused text control, Delete deletes forward, a click in a text control places the caret; all restart the blink. | `cli` | covered by mock-`Doc` shell tests | ⬜ |
| **E84-M6** | **Integration**: caret geometry uses `textarea_lines` (soft wraps); hidden elements are not focusable; real-`Page` shell tests (type, move left, insert in the middle; click to place); example page. | `paint`, `cli`, docs | covered by shell tests; `render` PNG byte-identical | ⬜ |

## Non-goals (deferred)

- Selection (Shift+arrows, drag, double-click word), clipboard, undo.
- Up / Down caret movement between textarea lines; textarea scrolling.
- IME composition; bidi / RTL editing.
