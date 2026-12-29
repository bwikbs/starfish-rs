# Roadmap — Epic 191: what a page hears of a paste

A page could not refuse a paste, a cut or a typed character in a text field, an editing host was told that a paste is
typing, and two copied paragraphs came out as one line.

| Milestone | What | Where | ✅ |
|---|---|---|---|
| **E191-M1** | Cut and paste have `beforeinput` and `input` with `deleteByCut` and `insertFromPaste`: `data` in a text control, a `dataTransfer` in an editing host (for a drop, too). They go where the selection is, also if a script put it there without the focus. | `crates/paint/src/textsel.rs`, `drag.rs`, `crates/engine/src/clipboard.rs`, `crates/js/src/dom/event.rs` | ✅ |
| **E191-M2** | A copy has `text/html`: the selection with the formats, the list or the table it is in. `clipboardData` of a paste gives it, and what a `copy` listener sets as HTML is kept. | `crates/dom/src/lib.rs` (`selected_html`), `crates/js/src/dom/clipboard.rs`, `clipboard.js` | ✅ |
| **E191-M3** | Copied text reads as on the page: line breaks between blocks, no text that is not shown. In an editing host each line of a paste is one. `getSelection().toString()` gives the selected text of a field with the focus. | `crates/layout/src/rendered.rs` (`innerText` uses it, too), `crates/dom/src/editing.rs` | ✅ |
| **E191-M4** | A character typed or deleted in a text control has a `beforeinput` that can be cancelled. | `crates/engine/src/shell.rs` | ✅ |

WPT: 14,697 → 14,707 of 16,544 tests, 81,978 → 82,036 subtests.

## Not done

- A paste in an editing host is still without its formats. The HTML has to go through a filter first (scripts, `on…`, `javascript:`).
- The HTML stays in the process: the tools for the system clipboard take one type at a time. Another program gets the text.
- Styles from a sheet are not in the copied HTML.
- `getSelection().toString()` of the document has no line breaks yet.
- `beforeinput` for the arrow keys and the buttons of a number input; Ctrl+Backspace.
