# Roadmap — Epic 136: selectors, shadow trees, `display: contents`

Runs after Epic 131. Failing reftests of css/css-shadow, css/selectors,
css/css-display and css/css-pseudo, grouped by what is wrong in matching, the
cascade and box generation.

## Where it stands

Measured on the tests that failed at the last baseline (60), at commit
`8866dd1ae`: one of them passed already. The table counts the ones that
changed, by the milestone that did it.

| Cause | Tests | Count |
|---|---|---|
| `:not()` took one compound without functional pseudo-classes, and not `:visited` | `dir-style-03a`, `-03b`, `not-links` | 3 |
| Selectors in a shadow tree did not see the host as `:host`, or saw it as an element; `::slotted()` had no pseudo-elements and nested slots | `host-*`, `featureless-*`, `slotted-*`, `css-scoping-shadow-host-functional-rule` | 10 |
| `@namespace` and `ns\|e` were not read | `is-default-ns-002`, `not-default-ns-002`; also css/css-namespaces (5) and `highlight-cascade-006` | 2 (+6) |
| Children of a `display: contents` element were built as those of a box of its own; such a pseudo-element, `<img>`, `<textarea>`… had a box | `display-contents-*` | 9 |
| `:required` and `:placeholder-shown` matched inputs of every type | `selector-*-type-change-*` | 4 |
| Text on its own colour was painted one step darker | `css-scoping-shadow-*` with hidden text | 6 |
| A `::placeholder` rule without a colour made the text black | `placeholder-excluded-properties` | 1 |

## Design

- **M1** (`css/src/parser.rs`, `selector.rs`): `PseudoClass::Not` holds a list
  of selectors, as `:is()` does; every reader of `Is` (specificity, cache key,
  restyle reach) reads `Not` with it. An unknown pseudo-class in it still
  makes the selector invalid; `:visited` has a variant that never matches.
- **M2** (`style/src/matching.rs`, `cascade.rs`): going up from a shadow tree,
  the matcher ends at the host with `host_from`: three answers, where `None`
  is "this selector may not match a featureless element" (so that `:not(div)`
  does not match it). `foreign_rules` collects the rules of other trees for an
  element or one of its pseudo-elements: `::slotted()` through each nested
  slot, then `:host`. A declaration has a context (how deep its tree is),
  which the cascade compares after origin and importance.
- **M3** (`css`, `style`, `dom`, `html`, `js`): a compound has a namespace. The
  parser fills in the default one, except for a subject without a type selector
  in an argument. `Document::namespace` infers an element's namespace from the
  tree; the XML parser and `createElementNS` set it where that is wrong.
- **M4** (`layout/src/boxtree.rs`): `push_children` adds the children of a
  `display: contents` element to the list of the box around, with that box's
  `display`.
- **M5**–**M7**: one place each (`matching.rs`, `ua.rs`; `raster.rs`; `ua.rs`).

## Milestones

| # | What | Files | Check | Status |
|---|---|---|---|---|
| **E136-M1** | `:not()` takes a list of complex selectors. | `css`, `style` | `not-links` | ✅ |
| **E136-M2** | The featureless host; `::slotted()::before`; contexts in the cascade. | `css`, `style` | `css/css-shadow`, `featureless-*` | ✅ |
| **E136-M3** | Namespaces in selectors. | `css`, `style`, `dom`, `html`, `js` | `*-default-ns-*`, css/css-namespaces | ✅ |
| **E136-M4** | `display: contents` children belong to the box around. | `boxtree.rs` | `display-contents-*` | ✅ |
| **E136-M5** | `:required`, `:placeholder-shown` by type. | `matching.rs`, `ua.rs` | `selector-*-type-change-*` | ✅ |
| **E136-M6** | Text over its own colour does not show. | `raster.rs` | `css-scoping-shadow-*` | ✅ |
| **E136-M7** | The placeholder's grey is in the UA sheet. | `ua.rs` | `placeholder-excluded-properties` | ✅ |
| **E136-M8** | Integration: every list against `tests/wpt/baseline/`; bench; HANDOFF. | docs | `docs/WPT.md`, Epic 133–138 | ✅ |

## Left

- `is-default-ns-003`, `not-default-ns-003`, `sharing-in-svg-use`: the SVG
  painter reads `display` and `fill` from attributes and `style=""`, not from
  the style sheets.
- `css-scoping-shadow-assigned-node-with-rules`, `-slot-style`: hidden text in
  an `overflow: hidden` box is still one step off.
- `shadow-link-rel-stylesheet`: a `<link>` in a shadow tree is not loaded.
- `display-contents-first-letter-002`: the first letter inherits from the
  block, not from the element its text is in; layout would need a second cascade.
- `display-contents-td-001`: the `vertical-align` of a `display: contents`
  cell still moves its text (`inline.rs`).
- `display-contents-unusual-html-elements-none`: nothing is drawn for them now;
  the `overflow: hidden` body does not collapse its margin (`block.rs`).
- `display-flow-root-002`: a flow root of zero width beside floats (`block.rs`).
- `dir-style-01a`, `-01b`: glyph positions in nested inlines.
- `active-selection-*`, `highlight-*`, `selection-link-*`: `::selection` is not
  cascaded (`style/src/selection.rs`); it needs to become a real pseudo-element.
- `marker-animate-002`, `marker-tab-size`, `marker-text-emphasis`: markers do
  not take these properties.
- Not done: `:host-context()`, namespaces in attribute selectors and in nested
  rules, the default namespace for subjects in `:has()` and `::slotted()`.

## Results (M8)

- `docs/WPT.md`, Epic 133–138: `css_css-shadow`, `css_selectors`,
  `css_css-display`, `css_css-namespaces` reftests; no loss.
- A page of 1600 rules renders as fast as before (`docs/BENCH.md`).
