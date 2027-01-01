# Roadmap — Epic 223: live ranges

The points of a `Range` and of the selection move with the document (DOM §5.5), so that what a page keeps over an edit — a highlight, a caret, a mark in a text — is still where it was.

| Milestone | What | Where | ✅ |
|---|---|---|---|
| **E223-M1** | Nodes that come and go, `CharacterData` methods, `splitText()` and `normalize()` move the points in and after them; so do editing and `document.write()`. A `Range` that scripts dropped is forgotten, so that a page with many does not become slower with every edit. | `Document::{move_points, replace_data, add_range}` | ✅ |
| **E223-M2** | `createRange()` of a document a script made begins in it. `selectNode()` and the like throw for a node without a parent. Points in a shadow tree are in another tree than those around it; only a selection may go over its edge. | `js/src/dom/range.rs` | ✅ |
| **E223-M3** | `isEqualNode()` and the names of nodes of the document of a frame: what scripts said of them is looked up in the realm of their document. | `frames::with_owner` | ✅ |

WPT: 30,207 of 31,802 → 30,239 of 31,830.

## Not done

- A range in the document of a frame that a script of another one sets (`WrongDocumentError` here).
- `OpaqueRange` (tentative).
- `Selection.modify()` by lines, by words of some languages, and in text of two directions.
