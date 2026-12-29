# Roadmap — Epic 182: the style of an element of another page

`getComputedStyle` threw for an element of a frame's document, and gave one that had been moved to another document the
style of whatever had its place in this one.

| Milestone | What | Where | ✅ |
|---|---|---|---|
| **E182-M1** | An element has the style of the page it is in, whichever window's `getComputedStyle` is asked. | `crates/js/src/dom/computed.rs`, `computed.js` | ✅ |
| **E182-M2** | An element in no page (detached, outside the flat tree, of a parsed document) has no style: length 0 and empty values, as in Chrome. The declaration is live: it has values once the element is in a page. | the same | ✅ |

## Not done

- In an `<iframe>` with `display: none`, or right after it was removed, Chrome has no style; here there still is one.
