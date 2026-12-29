# Roadmap — Epic 189: typed spaces show

In an editing host, a space typed at the end of a line, or a second one, collapsed and did not show; a line whose last
character was deleted closed up.

| Milestone | What | Where | ✅ |
|---|---|---|---|
| **E189-M1** | The spaces around the caret that showed before an edit, and those typed, show after it: `&nbsp;` where a plain one would collapse, plain ones between so that lines can break. Spaces that did not show (indentation) stay as they are. Backspace takes a run that shows as one space at once. `execCommand` knows `white-space` too. | `crates/dom/src/editing.rs`, `crates/paint/src/editing.rs`, `crates/js/src/dom/editing.rs` | ✅ |
| **E189-M2** | An emptied line gets a `<br>`, in its format; an emptied host has only that. The `<br>` goes before the text that replaces it is put in. | `crates/dom/src/editing.rs` | ✅ |
| **E189-M3** | Shift+Enter is a newline where newlines are kept; Enter in a `plaintext-only` host is `insertLineBreak`; Enter in a format goes on in it. | the same | ✅ |
| **E189-M4** | `innerHTML` and `outerHTML` write a no-break space as `&nbsp;`. | `crates/dom/src/lib.rs` | ✅ |

WPT `testdriver/editing`: 375 → 393 of 463 tests.

## Not done

- Ctrl+Backspace and Ctrl+Delete take a character, not a word.
- Spaces next to the caret but in the next inline element (`a <b>|b</b>`) are not looked at when it is emptied.
- An editing host with nothing in it has no height (Chrome gives it a line).
