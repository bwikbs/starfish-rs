# Roadmap — Epic 123: DOM collections, traversal and node operations

Runs after Epic 122. `dom/` is the core of what scripts do, and
`dom_basic` failed 62 of 179 testharness files at `04bd6d4d8`. Three
groups are small and common: `getElementsByClassName()` and
`getElementsByTagName(NS)()` gave a snapshot array where the DOM gives a
live `HTMLCollection`; `TreeWalker` treated `FILTER_REJECT` as
`FILTER_SKIP`, walked only the page's document and had no `root`, `filter`
or settable `currentNode`; and the node operations missed a few checks
(`Document.append()`, `insertAdjacent*()`, `textContent = undefined`,
`normalize()` of empty text, `document.cloneNode()`).

## Where it stands

Measured at `04bd6d4d8` (after Epic 122):

| Group | Fail | What is wrong |
|---|---|---|
| `getElementsByClassName-*`, `*-getElementsByTagNameNS` | 13 | an array, not a live `HTMLCollection` |
| `dom/traversal/` | 7 | `TreeWalker` an MVP; `NodeFilter` has 7 of 16 constants |
| `dom/nodes/` node operations | ~10 | see above |

## Design

- **M1**: `html.js` wraps the three methods: each call gives a live
  collection (the `collection()` that `document.forms` uses) that reads
  the list again only when the document's `mutation_version` moved
  (`native.version(node)`).
- **M2**: `TreeWalker` in `html.js`, the DOM §6.2 algorithms as written,
  over the nodes' own accessors; the Rust class stays as the interface
  object.
- **M3**: the node operations, each by the DOM's algorithm.

## Milestones

| # | What | Files | Check | Status |
|---|---|---|---|---|
| **E123-M1** | Plan; live `getElementsBy*()`. | `js/src/dom/html.js`, `html.rs` | `getElementsByClassName-*` | ✅ |
| **E123-M2** | `TreeWalker`; `NodeFilter` constants. | `html.js`, `traversal.rs`, `document.rs` | `dom/traversal/` | ✅ |
| **E123-M3** | Node operations. | `node.rs`, `members.rs`, `document.rs`, `dom/src/lib.rs` | `dom/nodes/` | ✅ |
| **E123-M4** | Integration: every list against `tests/wpt/baseline/`; example; bench; HANDOFF. | docs | no loss | ✅ |

## Results (M4)

Every list against `tests/wpt/baseline/` (2026-12-22): no loss.
`dom_basic` 117 → 143 / 179 (subtests 1,400 → 1,469), `html_basic`
354 → 355, `html_textfieldselection` subtests 723 → 740, `pointerevents`
33 → 34. Bench the same (`docs/BENCH.md`); golden unchanged; example
`docs/examples/e123.html`.

## Found and fixed during the epic

- `cloneNode()` of a document gave a `<div>` (a branch marked "not
  reached"): the `Document.append()` tests clone one.
- `createDocumentType()` dropped the public and system identifiers, so
  `isEqualNode()` could not tell doctypes apart.

## Left

- `Attr` is not a `Node` (`isSameNode`, `baseURI` of an attribute).
- Adopting into another document keeps `ownerDocument`; an XML document
  is an `HTMLDocument` with upper-case `tagName`s; no `createCDATASection()`.
- Lone surrogates in `CharacterData` (the DOM keeps UTF-8).
- `document.contentType` of non-HTML documents (10 files).
- Quirks-mode case-insensitive class matching in `getElementsByClassName`.
