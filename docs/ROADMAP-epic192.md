# Roadmap — Epic 192: a paste with its formats

A paste in an editing host was only text, and there was no `insertHTML` command, which editors use for theirs.

| Milestone | What | Where | ✅ |
|---|---|---|---|
| **E192-M1** | Nodes go in at the caret: inline ones on its line; of several blocks the first goes on the caret's line and the rest of that line on the last. Items go into the list the caret is in. | `crates/dom/src/editing.rs` (`insert_nodes`, `Edit::InsertNodes`) | ✅ |
| **E192-M2** | A paste in `contenteditable` puts in the clipboard's HTML. Any page may have written that, so only listed elements, attributes, text styles and URL schemes get through; the rest is left out. `plaintext-only` gets the text. A copy has whole URLs. | `crates/paint/src/pasted.rs`, `textsel.rs` | ✅ |
| **E192-M3** | `document.execCommand("insertHTML")`: the page's own markup, not filtered; as with `innerHTML`, no script in it runs. In `plaintext-only` it gives its text. | `crates/js/src/dom/editing.rs` | ✅ |
| **E192-M4** | An editing host that gets the focus has the selection in it also when it is empty, or by Tab: a paste went to the one before. | `crates/js/src/dom/selection.rs` (`enter_host`), `node.rs` | ✅ |

WPT: 14,707 → 14,716 of 16,544 tests.

## Not done

- A link may be put in a link, and a table's cell outside of a table (the editing draft splits what they would be in).
- Styles from a sheet are not in the copied HTML, so a paste has the look of the page it goes into.
- HTML from another program: the tools for the system clipboard give the text only.
- Dropped text still has no formats.
