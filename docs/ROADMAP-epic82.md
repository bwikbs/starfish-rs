# Roadmap — Epic 82: pointer fidelity (mouse events, accurate hit-testing, element scrolling)

Scripts only ever see `click`; the hit-test list ignores stacking, transforms
and scrolled containers; and the wheel can only scroll the page, never an
`overflow: auto` box. This epic fixes the pointer path end to end.

Planned for concurrent implementation: M1 is the shared interface (landed
first); M2 (`js`), M3 (`paint`) and M4 (`cli`, tested against a mock `Doc`)
touch disjoint crates and run in parallel; M5 integrates and verifies.

| Milestone | Scope | Crates | Done-when | Status |
|-----------|-------|--------|-----------|--------|
| **E82-M1** | **Interface**: `Page::dispatch_mouse` and `Page::scroll_by` (stubs), `PageInfo::scrollers` (empty). | `paint` | compiles; existing tests unchanged | ✅ |
| **E82-M2** | **Mouse events in scripts**: host dispatch with numeric init (`clientX`/`clientY`/`pageX`/`pageY`/`button`/`buttons`/`detail`) and per-event bubbling (so `mouseenter` / `mouseleave` do not bubble; every event stays cancelable); `MouseEvent` fields readable in listeners. | `js` | a listener reads the coordinates and button; non-bubbling events stay on the target (tested) | ✅ |
| **E82-M3** | **Accurate hit-testing + element scrolling**: `PageInfo::hit` in paint order (z-index / positioned / later-painted wins), mapped through ancestor transforms and scroll offsets and clipped by `overflow` ancestors; `PageInfo::scrollers`; `Page::scroll_by` moves a container's scroll offset. | `paint` | a positioned overlay, a transformed box and a scrolled child each hit-test where they are painted; `scroll_by` shifts the painted content (tested) | ✅ |
| **E82-M4** | **Shell pointer path**: `mousemove` / `mouseover` / `mouseout` / `mouseenter` / `mouseleave` on pointer motion, `mousedown` / `mouseup` around `click`, `dblclick`; the wheel scrolls the innermost scroller under the pointer and falls through to the page at its limit. | `cli` | event order and wheel routing covered by mock-`Doc` shell tests | ✅ |
| **E82-M5** | **Integration**: `Page::dispatch_mouse` → script session; real-`Page` shell tests (hover handlers, drag-style mousedown/move/up, wheel inside a scroller); example page. | `paint`, `cli`, docs | covered by shell tests; `render` PNG byte-identical | ✅ |

## Non-goals (deferred)

- Pointer Events / touch, pointer capture, drag and drop, `contextmenu`.
- Horizontal page scrolling, smooth / inertial scrolling, scroll events.
- Text selection and caret.
