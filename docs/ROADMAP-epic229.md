# Epic 229: shadow parts, and names of a shadow tree

CSS Shadow Parts 1 and what was missing of CSS Scoping 1. Of the 86 tests of `css/css-shadow` that were not switched on, 9 passed.

## How

- `PseudoElement::Part` has the names and the compound that follows them (`:hover`, `::before`); what comes before `::part()` is about the host.
- `foreign_rules` (`style/src/cascade.rs`) has those rules beside the ones with `:host` and `::slotted()`. From the tree of the part outwards, each tree has the names that the host gives out (`exportparts`). Their context is negative: an outer tree wins, or loses for what is important.
- `:host::part()` is a rule of the part's own tree, and is sorted among the others of it.
- `Scoped` keeps the rules with `::part()` apart, so an element with a `part` does not look at all rules of the page.

| | |
|---|---|
| M1 | `::part()`, `exportparts`, what may follow, and what a change of `part`, of a class or of `:hover` styles again |
| M2 | `:host-context()`, `:has-slotted`; bare `::slotted` and `:host()` are no selectors |
| M3 | `@keyframes` of a shadow tree: a name is looked up in the tree of the declaration, then around it |

WPT: 30,986 of 32,595 → 31,049 of 32,658. 63 tests were switched on, of which 60 pass; three others that were on pass as well.

Found on the way: `anchor-scope: all` counted for the names of every tree, not for those of the tree it is set in.

## Not done

- `@font-face` in a shadow tree, which has no effect (5 tests).
- `@import` in a `<style>` of a shadow tree, and `<link rel=stylesheet>` there: what loads sheets looks at the document alone.
- `:has-slotted()` with an argument (tentative, 11 tests).
- `::details-content` and `::file-selector-button` have no box of their own, so `::part()::file-selector-button` styles nothing.
- `:hover` is not there yet when `mouseover` is sent (not about parts).
- With `:host-context()` on a page with shadow trees, each change styles all again.
