# Roadmap — Epic 181: dragging selected text

A press on selected text dropped the selection, and nothing that was dropped on a text field got into it.

| Milestone | What | Where | ✅ |
|---|---|---|---|
| **E181-M1** | Selected text, of the document, an editing host or a text field, is dragged like an element: `dragstart` with its `text/plain`, and the rest of Epic 179's events. A press on it keeps the selection; without a drag the release puts the caret there. With Shift, or as the second press of a double click, a press selects as before. | `crates/paint/src/drag.rs`, `crates/engine/src/select.rs`, `shell.rs` | ✅ |
| **E181-M2** | A drop on a text field or an editing host puts the text there and selects it, if the page does not cancel `drop`; also that of a link, its address. From where it can be edited it moves (`deleteByDrag`, then `insertFromDrop`), else it is copied. Onto itself nothing happens. | `crates/paint/src/drag.rs`, `crates/js/src/dom/clipboard.js` | ✅ |

## Not done

- In and out of frames.
- Ctrl to copy what would move.
- The dragged text is not shown at the pointer, nor a caret where it would go.
- `text/html`, and the `dataTransfer` of the `insertFromDrop` events of an editing host.
- WPT's tests of this (`html/editing/dnd/drop`) are manual, so no list has them. They also expect a `textInput` event,
  which is not fired.
