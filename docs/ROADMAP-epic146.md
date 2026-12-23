# Roadmap — Epic 146: scripts that build, change and measure large pages

Runs after Epic 144, beside Epics 139, 143 and 145. A script that found each
element by its id, or measured after each change, took time that grew with the
square of the page, and a node of a frame that was gone could end the process.
The measure here is time; WPT only guards against loss.

## Where it stands

55 small pages (one operation each, at a size n and at 4n) against the binary
of `main` at the start. CPU time of the process with the operation minus
without it, best of three, on a busy machine, in steps of 10 ms. What grew
faster than linear, or was slow, at 4n:

| Operation at 4n | Before | After | Cause |
|---|---|---|---|
| `getElementById` of each of 20,000 elements | 15,850 ms | 50 ms | M2 |
| the same, then `setAttribute` | 30,370 ms | 180 ms | M2 |
| the same, then `closest` and `matches` | 13,100 ms | 170 ms | M2 |
| `getElementById` and an insertion, 8000 times | 1,900 ms | 20 ms | M2 |
| `for (i < el.children.length)`, 2000 children | 270 ms | 10 ms | M2 |
| the same, with `className` set each time | 270 ms | 10 ms | M2 |
| `getElementsByTagName` list of 1000, `className` set each time | 850 ms | 10 ms | M2 |
| sort 2000 elements with `compareDocumentPosition` | 2,190 ms | 80 ms | M2 |
| `style.width`, then `offsetWidth`, 100 times of 4000 blocks | 5,870 ms | 970 ms | M3 |
| `textContent`, then `getBoundingClientRect`, the same | 5,570 ms | 940 ms | M3 |
| append a block, then `offsetHeight`, the same | 5,490 ms | 1,190 ms | M3 |
| `textContent`, then `offsetHeight`, 100 of 4000 list items | 5,190 ms | 800 ms | M3 |
| `focus()` and a new `value` of each of 2000 inputs | 35,820 ms | 7,120 ms | M3 |
| `offsetHeight` and `offsetTop` of each of 4000 blocks | 2,150 ms | 220 ms | M4 |
| an `IntersectionObserver` on each of 4000 blocks | 1,310 ms | 310 ms | M4 |
| a table of 2000 rows by `insertRow`, `insertCell` | 9,120 ms | 180 ms | M4 |
| sort the rows of that table by `cells[1]` | 1,820 ms | 290 ms | M4 |
| `dispatchEvent(new Event())`, 20,000 times | 2,980 ms | 1,070 ms | M4 |
| `classList.add` and `toggle` on 20,000 elements | 5,810 ms | 1,750 ms | M4 |
| two `style.x = …` on 20,000 elements | 880 ms | 770 ms | M4 |
| an `<ol>` of 4000 items: append and `offsetHeight`, 100 times | 90,600 ms | 3,900 ms | M9 |
| a page that is an `<ol>` of 10,000 items | 7,700 ms | 1,000 ms | M9 |
| `:nth-child()` and `:last-child` rules on 10,000 elements | 290 ms | 50 ms | M5 |

The others were linear and stayed as they were within the noise: `append` (20,000
elements in 180 ms), `insertBefore`, `remove`, `replaceChildren`, `innerHTML`,
fragments, `cloneNode`, a keyed list, a table by `createElement` or `innerHTML`,
`MutationObserver`, custom elements, `getComputedStyle` after changes, timers,
tree walkers, ranges, `<option>`s, shadow roots.

Crashes: 24 of 200 random pages that move nodes between the document, two
frames (one is removed on the way) and a `createHTMLDocument()` ended in a
panic; none of 700 do now. Trees 10,000 levels deep (parsed, built, cloned, moved,
measured, serialized) and texts of 5 MB ended no process before either.

## Design

- **M1** (`js/src/frames.rs`): `adopt` finds the frame a node comes from. Once
  that is gone it gave up in silence, and the caller used the node's number
  in its own document. It is an error now (`TypeError`, as every other member
  of such a node gives). `isEqualNode`, `createNodeIterator` and
  `createDocument` had the same mistake with nodes of a living frame. The
  variadic insertion methods turn their strings into text before they take the
  nodes: a `toString` can move them.
- **M2** (`js/src/dom/{html,node,document}.rs`, `dom/src/lib.rs`): `NameIndex`,
  made in E144-M11 for the names of `window`, holds all ids and names of the
  document at once. New and renamed nodes are added when it is asked; an entry
  is checked against the node. One that has left the document is dropped where it
  is found (M7: a page that renders again and again leaves many) and added again
  when it, or what it is in, gets a parent (`Document::take_renamed`). Where two
  nodes match, the tree is walked for the order. A search below another node walks
  that tree, as before. `Document::number_child_list` gives a child list a
  number that holds until it changes. `list_version` counts the changes of the tree and of
  `class` attributes.
- **M3** (`layout/src/{lib,boxtree,block,cache}.rs`, `js/src/dom/shown.rs`,
  `style/src/restyle_mutation.rs`): the partial layout of Epic 103 was there,
  but each changed node had its parent built and laid out again.
  `damaged_node` says what a change is to the boxes: nothing for `class`,
  `style`, `id`, `title`, `data-*`, `aria-*` (the styles have their own
  damage), the element alone for its child list. `relaid` compares the boxes
  built again with those before, so the children up to the first that is new
  or gone are kept. An element keeps those after it where they are when it is as
  high as before at the same place. (A new
  child is cascaded alone since E139-M18.) The focus goes through
  `restyle_interaction`, as in `Page`. `pin` is left out on a page without a
  fixed or sticky box.
- **M4** (`js/src/dom/{event,html,geometry}.rs`, `layout/src/rects.rs`): the
  shims gave the state of an event one `defineProperty` each, and read token
  lists and table rows with array methods; natives do that now. A list such as
  `table.rows` is read again only after a change. `Line` follows the parents of
  an element down the box tree. The engine compiles a regular expression each time
  it comes to the literal: those on hot paths are kept.
- **M7** (the review): layout reads the document for what no box says (the options
  of a `<select>`, a `colspan`), so the way
  to each changed node is laid out again; a node put in a list outside of its items builds the list again, whose
  later items count it; a `<details>` whose children moved is styled whole. The
  root element has a box even with `display: none`.
- **M8** (`js/src/dom/live.rs`): `children`, `childNodes`, `querySelectorAll()` and
  all lists of `html.js` and `options.js` are proxies around a `List`: the
  children of a node, nodes for good, or what a function of the shim reads.
  `get` and `has` are natives, the other traps are one handler in `html.js`. The
  children are read once for each number of the child list, so 10,000 turns of
  `el.children[i]` take as long as with an array, and a loop that takes the
  first child out 10,000 times 140 ms in place of 3.7 s. `forEach` and the
  iterators are those of `Array.prototype`, as the standard says: they see the
  list change.
- **M9** (`layout/src/boxtree.rs`): `numbers_of` numbers a list once for each
  build of boxes (`KeepNumbers`); it was done for each item.
- **M5** (`dom/src/lib.rs`): `count_siblings` keeps, for each long list, the last
  element asked for and its count.

`STARFISH_CHECK_INCREMENTAL=1` checks the new steps too (each rectangle is also
looked for in the whole tree): 700 random pages of changes, reads and focus
moves, and every page in `docs/examples`.

## Milestones

| # | What | Files | Check | Status |
|---|---|---|---|---|
| **E146-M1** | Nodes of a frame that is gone; `isEqualNode`, `createNodeIterator`, `createDocument`, `toString` arguments. | `js/src/{frames,dom/node,dom/members,dom/document,dom/traversal}.rs` | `tests/e146_dom.rs`; random moves | ✅ |
| **E146-M2** | An index of ids and names; kept child lists; `compareDocumentPosition`; list versions. | `js/src/dom/{html,node,document}.rs`, `html.js`, `dom/src/lib.rs` | `tests/e146_dom.rs` | ✅ |
| **E146-M3** | Less layout and style after a change. | `layout/src/*`, `style/src/restyle_mutation.rs`, `js/src/dom/shown.rs` | `layout/src/e103_tests.rs` | ✅ |
| **E146-M4** | Events, token lists, tables, live lists, rectangles. | `js/src/dom/{event,html,geometry}.rs`, `layout/src/rects.rs`, shims | `tests/e146_dom.rs`, `layout` | ✅ |
| **E146-M5** | Sibling counts. | `dom/src/lib.rs`, `style/src/matching.rs` | `dom` | ✅ |
| **E146-M7** | The review: rectangles of `absolute` and floating inline elements, selects, lists, hidden roots, rendering again with the same ids, frozen child lists, shadow roots in `compareDocumentPosition`. | as above | the tests of those files | ✅ |
| **E146-M8** | Live `HTMLCollection` and `NodeList` objects. | `js/src/dom/live.rs`, `html.js`, `options.js` | `tests/e146_dom.rs` | ✅ |
| **E146-M9** | A list numbered once. | `layout/src/boxtree.rs` | `layout` | ✅ |
| **E146-M6** | Integration. | docs | | |

## Left

- A table, a flex or a grid container that holds the change is laid out whole
  (`Reuse` in `layout/src/cache.rs`): 20 changes and reads in a table of 2000 rows
  take 990 ms, in a column flex container of 2000 items 360 ms, both as before.
  An application with `display: flex` around everything pays this at each forced
  layout. It needs places relative to the parent.
- A read after a change still walks the whole page a few times (a copy of the
  kept box tree, the comparison of the documents, the boxes of the parent of a
  new child): some milliseconds at 4000 elements.
- Costs in the engine (Boa), not touched: `s += x` copies the whole string
  each time (`JsString::concat_array`: 20,000 additions of a short text take
  410 ms, the square of the length); the garbage collector is 20 to 40 % of the
  event, `classList` and custom element pages (`boa_gc::Collector::collect`); a
  regular expression literal is compiled at each evaluation.
- `flex` nested 800 levels deep takes 12 s, 10,000 levels more than two
  minutes. Nothing breaks; no page does it.
- Moving a subtree deeper than 512 levels to a frame cuts it there
  (`MAX_DOM_DEPTH`), as before.
- A node taken out of a frame that was removed cannot be put into another
  document a task later: the engine has let go of the frame.
