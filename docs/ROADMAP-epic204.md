# Roadmap — Epic 204: container queries as scripts see them

`@container` was applied to what is painted, but not to what `getComputedStyle()` and the geometry members say, and most of
its tests stopped at `CSS.supports("container-type:size")`, which was false for any declaration without parentheses.

| Milestone | What | Where | ✅ |
|---|---|---|---|
| **E204-M1** | `CSS.supports("width: 1px")`. Styles and boxes that scripts read are made for the measured sizes of the query containers, as many times as there are containers in each other. What a change reaches is worked out for `@container` rules, too; the page is styled in full only where the size of a container, or what may be asked of one, is another. | `crates/style/src/supports.rs`, `crates/layout/src/containers.rs`, `crates/js/src/dom/shown.rs`, `restyle_mutation.rs` | ✅ |
| **E204-M2** | The prelude has a parser of its own: a name alone, lists, `style()` with ranges, values with `em`, `cq*` and `var()`; an invalid rule is dropped. The container is the nearest one that has the axes that are asked for. Names are case-sensitive. | `crates/css/src/container.rs`, `crates/style/src/container.rs` | ✅ |
| **E204-M3** | `cq*` units take each axis from the nearest container that has it, and the viewport without one. | `Viewport::container_unit`, `Around::viewport` | ✅ |
| **E204-M4** | `@container` in shadow trees (with `:host` and `::slotted()`) and for pseudo-elements, whose element can be the container. | `Blocks`, `foreign_rules`, `cascade_pseudo` | ✅ |
| **E204-M5** | `CSSContainerRule`: `conditions`, and names and conditions as they are serialized. | `crates/js/src/dom/sheets.js` | ✅ |

WPT: 25,574 of 27,275 → 25,676 of 27,377. 93 testharness tests and 9 reftests that were switched off are on again.

20 changes that a script makes and reads on a page with 1,500 containers: 0.89 s (0.83 s before, when the answers left
`@container` out); without containers 0.73 s (0.74 s).

## Not done

- `scroll-state()` queries.
- A container whose size, type or name is animated is asked without the animation by scripts.
- `cqi` and `cqb` follow the writing mode of the parent, not that of the element itself.
- A rule in a `@container` comes after all others of the same specificity, also after those later in the sheet (as before).
- `lh`, `cap` and the root font units; `ident()`; `@media` with `cq*`; `::part()` and `::backdrop` in `@container`.
- A frame that its parent page resizes is not styled again until the next frame.
- `container-type` does not contain counters.
- Containers more than 12 deep in each other may not settle.
