# Roadmap — Epic 155: a change in a shadow tree

Runs after Epic 154, which made small changes restyle little, but for those in a shadow tree or in
what its slots show: there the page was styled and its boxes were built as a whole.

## Milestones

| Milestone | What | Where | ✅ |
|---|---|---|---|
| **E155-M1** | `restyle_mutation` and `restyle_interaction` work in shadow trees. The same sheets of many trees are parsed once and share what they matched. | `style/src/{scoped,restyle_mutation,lib}.rs` | ✅ |
| **E155-M2** | The box tree is patched there, too, along the tree that is shown. | `layout/src/{boxtree,lib,rects}.rs` | ✅ |

## How it works

- **The tree that is shown.** `Document::flat_parent` goes from what is in a shadow root to the host
  and from what a slot shows to the slot. It has no answer for what is not shown. `composed_parent`
  gives the parent for that.
- **Which rules count.** For a changed node, those of the document, of the trees around it, of its own
  shadow tree (`:host`) and of the trees it is slotted into (`::slotted`): `scoped::around`.
- **Slots.** When the children of a host, a `slot` attribute or a slot changed, the host is
  cascaded with all in it; what no slot shows any more loses its style.
- **Sheets.** A tree whose sheets are others than before (`StyledTree::scopes`) is cascaded whole, and
  only that.
- **Boxes.** A changed node in a shadow tree builds the boxes of the host again when the host has
  children a slot may show, else those around the node.

Two mistakes of the full cascade came to light: `::first-line` styled what is in a shadow tree by
the rules of the document, and a text that became empty or not did not move the first line.

## Speed

A page of cards, each with a shadow tree. In one after another a class and a text change, and the page
is laid out: milliseconds of CPU for each change. "No shadow" is the same page without them.

| Cards | Before | After | No shadow |
|---|---|---|---|
| 200 | 13.8 | 0.5 | 0.3 |
| 1000 | 81.0 | 4.0 | 2.3 |

`E103_SEEDS=60` makes 156,000 random changes in thirteen documents, three with shadow trees, and
compares each with the full cascade; about 83 % are answered without it in those three. The random
test of the layout runs its documents a second time with shadow trees.

## Not done

- `slot.assign()`, `@scope`, and animations by scripts in shadow trees still restyle the page as a whole.
- A shadow tree with a counter in what its slots show does so when the slots change.
