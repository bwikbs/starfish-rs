# Roadmap — Epic 77: interaction states (`:hover`, `:active`, `:focus`, `:target`)

The window (Epics 75–76) shows a static page: nothing reacts to the pointer.
This epic makes the dynamic pseudo-classes work end to end — the shell tracks
the pointer/focus/fragment, hands the state to the page, and the cascade
matches against it.

Planned for concurrent implementation: M1 is the shared interface (landed
first); M2 (`css`+`style`), M3 (`cli`) and M4 (`paint` image cache, independent)
touch disjoint files and run in parallel; M5 integrates and verifies.

| Milestone | Scope | Crates | Done-when | Status |
|-----------|-------|--------|-----------|--------|
| **E77-M1** | **Interface**: `dom::Interaction { hover, active, focus, target }` on `Document`; `PageInfo::hit` (border box + element of every box, innermost last); `Page::set_interaction`, `Page::focusable_ancestor`, `Page::fragment_target`. | `dom`, `paint` | hit list / focus / target lookups tested | ✅ |
| **E77-M2** | **Selectors**: parse `:hover`, `:active`, `:focus`, `:focus-visible`, `:focus-within`, `:target`; match them against `Document::interaction()` (`:hover`/`:active` also match ancestors of the state element; `:focus-within` matches the focused element and its ancestors). With the default (empty) state nothing matches → renders byte-identical. | `css`, `style` | each pseudo-class matches exactly the expected elements (tested) | ✅ |
| **E77-M3** | **Shell state tracking**: the window derives hover (element under the pointer), active (while the button is held), focus (click → `focusable_ancestor`; click elsewhere clears) and target (current URL fragment), and re-renders when the state changes. | `cli` | pure `node_at` hit-test unit-tested; state changes trigger a re-render | ⬜ |
| **E77-M4** | **Decoded-image cache**: `Page` keeps decoded images across renders (keyed by resolved URL), so resize / hover / animation frames stop re-decoding every image. | `paint` | a second `render` decodes nothing (tested); pixels byte-identical | ⬜ |
| **E77-M5** | **Integration**: end-to-end check (a `:hover` rule changes pixels through `Page::set_interaction` + `render`), example page. | `paint`, docs | hover render differs from idle render (tested) | ⬜ |

## Non-goals (deferred)

- DOM events to scripts (`click`, `mouseover`, `focus`…): needs a JS context
  that outlives `Page::load`.
- Keyboard focus traversal (Tab), `:focus-visible` heuristics (treated as `:focus`).
- Hit-testing through z-index / transforms (tree-order approximation).
- `:visited`, `:link` history state.
