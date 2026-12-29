# Roadmap — Epic 195: what the user did, and `showPicker()`

`navigator.userActivation` said that the user never did anything, and `showPicker()` was missing, so a page could not
open a `<select>` from a button of its own.

| Milestone | What | Where | ✅ |
|---|---|---|---|
| **E195-M1** | `navigator.userActivation`: a key (not Escape), a press of the mouse, or a finger or pen that is lifted counts for 5 s, in the document, those around it and those of its origin below it. What uses it spends it for the whole page. That the user was there once stays when a frame goes to a page of the same origin. | `crates/js/src/frames.rs` (`activate`, `activation`), `crates/js/src/dom/event.rs` | ✅ |
| **E195-M2** | `select.showPicker()` opens the list. On an `<input>`, `showPicker()` makes the same checks and spends the gesture, as does `click()` on one with a picker. | `crates/js/src/dom/window.js`, `crates/engine/src/shell.rs` | ✅ |

WPT: 14,763 → 14,781 of 16,544 tests.

## Not done

- No `<input>` has a picker (colour, date, file), so there is nothing to show.
- A `<select>` in a frame does not open by `showPicker()`.
- Nothing else asks for a gesture yet; there is no fullscreen and no `window.open()`, with which 9 of the tests in
  `html/user-activation` look at it.
