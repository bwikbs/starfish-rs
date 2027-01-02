# Epic 231: the CSSOM as the standards have it, and the order of nested rules

What was left of WPT's `css/cssom`, with what it touches: nesting, namespaces, media text, the events of style sheets. 77 testharness tests there failed before.

## How

| | |
|---|---|
| M1 | The text of selectors, identifiers, strings and media queries is made in Rust from the parser's tokens (`css/src/parser/text.rs`), not with regular expressions. Attribute selectors know their namespace. |
| M2 | `CSSStyleRule` is a `CSSGroupingRule` with `CSSNestedDeclarations`. `CSSPageRule` and `CSSMarginRule`, `@font-feature-values`, the order of `@import` and `@namespace`, `CSSImportRule.styleSheet`, `baseURL`. |
| M3 | The preferred set of style sheets, and sheets that are `disabled` or enabled by a script (`Document::sheet_applies`). |
| M4 | Declaration blocks: what each kind of rule takes (`Kind`), `all`, important ones, shorthands that logical properties are between, `border-image` and `list-style`. |
| M5 | Computed styles: insets of relative and sticky boxes, pseudo-elements with a box of their own or none, frames that are not rendered or have a new size. `CSSStyleDeclaration` has what all blocks have, `CSSStyleProperties` the properties. |
| M6 | What is in a rule counts in the order it is written (`flatten` in `css/src/parser.rs`): declarations after a nested rule or at-rule come after it. `&` outside of rules has no specificity. A `<style>` whose children change is read again, and it has a `load` event. |
| M7 | `caretPositionFromPoint()`, `caretRangeFromPoint()`. |
| M8 | A linked or imported sheet needs the type `text/css`, but for one of the page's own origin in quirks mode. An import that is not there makes the event of its sheet an `error`. A link that was taken out has no event. |

M6 is what pages see: `p { color: red; @media all { color: lime } color: blue }` was lime.

M8 is as in browsers, but stricter than before: a sheet that a server sends as `text/plain` is not applied any more.

WPT: 31,213 of 32,821 → 31,544 of 33,139. What passes of the areas above was switched on, and what passed by now in other lists of CSS. `css/css-page` has a list for `testharness.js`.

## Not done

- `font-variant` as a shorthand, `generic()` font families, `marks` and `bleed` of `@page`, `alignment-baseline` and the like: the engine does not have them, and does not say so.
- `::picker()`, `::checkmark` and `::picker-icon` of `getComputedStyle()`, `::backdrop`, `::file-selector-button`.
- Entries of resource timing (`performance.getEntriesByType('resource')`); three subtests of constructed sheets wait for them.
- The URLs of a declaration block when the base URL of the document changes later.
- The contents of a `<template>` are of the document itself, so adopted sheets stay where they should be cleared or kept (`CSSStyleSheet-template-adoption.html`).
- Changes to the rules of `CSSImportRule.styleSheet` do not style the page.
- `cssRules` of a sheet that did not load is an empty list, not an error.
- `moveBefore()` starts animations again. `dom/nodes/moveBefore/continue-css-animation-left.html` passed by accident, as `left` was `auto` where it is `0px` now.
- The caret at a point in a text control is before its text, and that in a shadow tree at its host.
- `flex: 0` is written `0 1 0%`, where one test wants `0px`.
