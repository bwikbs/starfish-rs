# Roadmap — Epic 193: editing by word

Ctrl+Backspace, Ctrl+Delete, Ctrl+Left and Ctrl+Right went one character, and a page could not refuse a step of a number.

| Milestone | What | Where | ✅ |
|---|---|---|---|
| **E193-M1** | Ctrl+Backspace and Ctrl+Delete take the white space next to the caret and the word after it, in text controls and editing hosts, with `deleteWordBackward` and `deleteWordForward`. `getTargetRanges()` gives the word. A selection is deleted as without Ctrl. | `crates/dom/src/editing.rs` (`step_word`), `crates/paint/src/lib.rs` (`delete_word`), `crates/engine/src/shell.rs` | ✅ |
| **E193-M2** | Ctrl+Left and Ctrl+Right move, or with Shift extend, by the same words. | `crates/paint/src/lib.rs` (`CaretMove`) | ✅ |
| **E193-M3** | The arrow keys of a number input have a `beforeinput` that can be cancelled. | `crates/js/src/dom/html.js` | ✅ |

WPT: 14,716 → 14,722 of 16,544 tests, 82,052 → 82,087 subtests.

## Not done

- Words are told by kind of character: Chinese and Japanese text has no word boundaries.
- A number input shows no buttons to press (Chrome's are there under the mouse only).
