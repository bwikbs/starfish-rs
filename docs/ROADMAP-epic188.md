# Roadmap — Epic 188: a paragraph and a bare line join

Epic 109 joined two paragraphs in an editing host. When one side was a line in no paragraph of its own
(`<div>a</div>b<br>c`, `a<div><div>b</div>c</div>`), the wrong part moved or it lost its `white-space`.

| Milestone | What | Where | ✅ |
|---|---|---|---|
| **E188-M1** | One rule for each join: the line the deletion ends in goes to the end of the start's line, with its own `white-space`. What it leaves empty goes too. | `crates/dom/src/editing.rs`, `crates/paint/src/editing.rs` | ✅ |
| **E188-M2** | Empty or whole lines deleted before a block leave the block as it is; the `<br>` (or preserved newline) that ends a line before a block goes with the join. | `crates/dom/src/editing.rs` | ✅ |

WPT `testdriver/editing`: 253 → 375 of 463 tests, nothing lost.

## Not done

- A `<pre>` whose `white-space` the page's own style sheet sets does not keep it (`join-pre-and-other-block`): the style
  engine does not say which sheet a value is from.
- `getTargetRanges()` ends inside the block where Chrome ends before it, when only lines before it are deleted.
- In `white-space: pre`, lines of newlines only next to a block are skipped, not deleted.
