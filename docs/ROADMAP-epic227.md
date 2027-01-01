# Roadmap — Epic 227: CSS Anchor Positioning

Epic 71 had a sketch: one name per element, one map of names for the page, `anchor()` only as the whole value, nine areas, a flip. Of the 405 tests of `css/css-anchor-position` that were not switched on, 27 passed. This epic replaces it.

## How

- **Values stay text until layout.** A declaration of an inset, a margin, a size or an alignment with `anchor()` or `anchor-size()` in it is kept with the style (`AnchorData::pending`, by longhand). Where an absolutely positioned box is placed, each function is replaced by the pixels it stands for (or its fallback, or the declaration is unset), and the property is applied to a copy of the style by the same `apply_declaration` as in the cascade. So `calc()`, `min()`, nested fallbacks and the grammar are those that exist. Nothing is made for a box without such declarations.
- **`@position-try` and the tactics** work the same way: what they set is applied to the copy; `flip-*` swaps the sides of the copy. The first copy whose box fits its inset-modified containing block is the one that is placed.
- **Which element is the anchor** is decided in layout, by tree order, containing block, `anchor-scope`, top layer and tree scope; not by a map of names. For that absolutely positioned boxes are placed in the order of the specification: those of a containing block after all that is in it (`Absolutes`).
- **Scrolling.** A box remembers from which scroll offsets it was placed (`anchor::remember`, at the end of a frame) and goes on from there with its anchor, as the specification has it. A page with such a box is laid out again when something scrolls; others are not.
- `getComputedStyle` of an inset, a size or a margin reads the copy that was placed. Insets of any absolutely positioned box are now the ones used, as CSSOM says.

| Milestone | What | Where | ✅ |
|---|---|---|---|
| **E227-M1** | Grammar and computed values: `anchor()`, `anchor-size()`, `anchor-name`, `anchor-scope`, `position-anchor`, `position-area`, `position-try-*`, `position-visibility`, `safe anchor-center`. | `css/src/anchor.rs`; `style/src/anchor.rs` | ✅ |
| **E227-M2** | Finding the anchor; functions in all properties that take them; transformed and inline anchors; `getComputedStyle`. | `layout/src/anchor.rs`; `js/src/dom/computed.rs` | ✅ |
| **E227-M3** | `position-area` as the containing block, with its self-alignment; `anchor-center`. | `layout/src/anchor.rs` | ✅ |
| **E227-M4** | `@position-try` (with its tree and layer; `!important` and animations win over it), tactics, `position-try-order`, the last successful option; `CSSPositionTryRule`. | `css`, `style`, `layout`, `js` | ✅ |
| **E227-M5** | Scrolling with the anchor; `position-visibility`. | `layout/src/{anchor,pin}.rs`; `js/src/dom/shown.rs`; `paint` | ✅ |
| **E227-M6** | Implicit anchors (popovers and their invokers, pseudo-elements); `@container anchored(fallback)`. What is in the top layer is held by the page alone. | `dom`, `css/src/container.rs`, `layout` | ✅ |

Found on the way: a relatively positioned `<span>` with an absolutely positioned `<div>` in it reached to the start of its line; `<body onload="onload()">` called itself for ever; `offsetParent` of a popover in a positioned element.

WPT: 30,576 of 32,168 → 30,894 of 32,498. 330 tests were switched on (206 testharness, 1 testdriver, 123 reftests), of which 317 pass; `getComputedStyle-insets-grid` of `css/cssom` passes as well. One that passed while anchors were ignored fails: the reference of `scroll-to-anchored-fixed-000` has an absolutely positioned box with a default anchor, whose percentages are of all the page scrolls over, and is compared with a fixed one, where they are of the window.

## Not done

- Animations and transitions of anchored values (12 tests that are left off), and a `ResizeObserver` while nothing but an animation runs (8: `transform-01*`).
- Cut into columns or lines an anchor has one box here (about 20 reftests).
- Windows that scroll to the left or up, of pages in `rtl` or `vertical-rl` (7).
- `::part()`, `ident()`, `sibling-index()`, `::backdrop` with a style of its own, `computedStyleMap()`, `CSS.registerProperty()` (11). `CSSPositionTryDescriptors` is no `CSSStyleDeclaration`.
- An anchor that is `position: sticky` counts where it would be without that (4).
- A child that inherits what an anchored box got from a fallback gets what it had before.
- `revert` in a `@position-try` is `unset`; a shorthand there with one longhand that an `!important` declaration sets is left out whole.
