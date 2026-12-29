# Roadmap — Epic 179: drag and drop

Pages could not be told of a drag: a list that is sorted by dragging, or a board with cards, did nothing.

| Milestone | What | Where | ✅ |
|---|---|---|---|
| **E179-M1** | `DataTransfer` as HTML has it: `items`, `files`, `types`, `dropEffect`, `effectAllowed`, and what may be read when (all at `dragstart` and `drop`, only the types in between, nothing once the event is over). The data is copied from realm to realm, so a drag from one frame to another gives neither of them an object of the other. | `crates/js/src/dom/clipboard.js`, `clipboard.rs` | ✅ |
| **E179-M2** | The drag: `dragstart`, `drag`, `dragenter`, `dragleave`, `dragover`, `drop`, `dragend`, with the mouse, on `draggable` elements, images and links; Escape gives it up. The page gets `pointercancel` and then no pointer or mouse events until the end. | `crates/engine/src/drag.rs`, `crates/paint/src/drag.rs` | ✅ |
| **E179-M3** | What is dragged follows the pointer, half transparent. | `crates/engine/src/drag.rs` | ✅ |

## Measured

WPT, tests that pass:

| List (`testdriver`) | Epic 178 | now |
|---|---|---|
| `editing` | 127 / 463 | 251 / 463 |
| `pointerevents` | 150 / 229 | 151 / 229 |

## Not done

- Selected text is not dragged, and a drop on a text field types nothing into it.
- To and from other programs, and so files from a file manager.
- `setDragImage` only takes the usual image away. The page does not scroll when the pointer is at its edge.
- With a finger. (Chrome starts a drag after a long press.)
- To or from a frame with a script context of its own.
- `new DragEvent('drop', { dataTransfer: {} })` does not throw.
- Found on the way: `getComputedStyle` does not take an element of a frame's document.
