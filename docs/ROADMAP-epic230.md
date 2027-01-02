# Epic 230: declarative shadow roots, and the sheets of shadow trees

What was left of WPT's `shadow-dom/`, and the sheets that a shadow tree loads, which Epic 229 left out. 64 of the 209 testharness tests of `shadow-dom/` and `css/cssom` that were not switched on passed before, 88 do now.

## How

| | |
|---|---|
| M1 | Declarative roots are for the page, `document.write()`, `setHTMLUnsafe()` and `Document.parseHTMLUnsafe()`, not for `innerHTML` or `DOMParser`. A root has flags (`ShadowFlags`): clonable ones go with `cloneNode()`, serializable ones are in `getHTML()`. `attachShadow()` checks the host and the mode, and hands over a declarative root once. |
| M2 | `<link rel=stylesheet>` and `@import` in shadow trees. `shadow_sheets()` (`paint/src/lib.rs`) makes the list of files of each `<style>` and `<link>`, `Document::shadow_sheet` has it, and `parse_files` (`style/src/scoped.rs`) puts them in cascade order. The CSP and the `load` event hold there, too. |
| M3 | What scripts see: hit tests against any root, `offsetParent` in the flat tree, radio groups and form owners of their own tree, no `window.event` and no `document.currentScript` in shadow trees, custom highlights and the rectangles of a `Range` there |
| M4 | `NodeIterator` follows removed nodes. Its place is in the document (`Document::walk`), the algorithm in `html.js` beside that of `TreeWalker`. It also has `root`, `filter`, `referenceNode` … now. |

M4 was found by `gethtml-ordering.html`: a page that removed the nodes an iterator gave lost the rest of them.

WPT: 31,049 of 32,658 → 31,213 of 32,821. What passes of `shadow-dom/`, `dom/nodes`, `dom/ranges` and `dom/traversal` was switched on. Two tests of ranges in removed shadow trees ran without the mode they need, which was taken for `open`; they are in the lists with `?mode=` now. Of the one about the selection (tentative) both variants fail, as before.

## Not done

- Scripts do not run while the page is parsed, so a script before a declarative root cannot attach one first (4 tests).
- A tree that is made by `setHTMLUnsafe()` in a `<table>` context, and `document.write()` into a document without a window.
- `shadowRoot.getSelection()` (not standard), `shadowrootadoptedstylesheets` and `reading-flow` (tentative).
- A fragment link clicked by a script scrolls only once the script is done (`scroll-to-the-fragment-in-shadow-tree.html`).
- The focus stays at an element that is no longer shown.
- `@font-face` in shadow trees.
- Seen in `dom/nodes`, for an epic of its own: two attributes of one name in different namespaces, `createElement(':')`, `[*|attr]`, `[attr="x" i]` cases, `HTMLNess` after adoption.
