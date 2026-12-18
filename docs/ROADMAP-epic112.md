# Roadmap — Epic 112: shadow DOM slots, template content and shadow event paths

Runs after Epic 111. Same method: the failing subtests of the E108-M6
baseline (`tests/wpt/baseline/`), re-measured with the latest lists, grouped
by the behavior they need. The largest cluster left is `shadow-dom/`.

## Where it stands

| Cluster | List | Failing subtests (before) |
|---|---|---|
| No `slotchange` event | `shadow_dom_basic` | `slotchange-event` 32, `slotchange` 17 |
| No `slotAssignment: "manual"` / `slot.assign()` | `shadow_dom_basic` | `imperative-slot-api` 16, `-slotchange` 13 |
| `assignedNodes({ flatten })` ignores fallback and nested slots; `assignedSlot` shows closed trees; comments are slotted | `shadow_dom_basic` | `slots` 15, `slots-fallback` 13 |
| `template.content` is the template itself, so `querySelectorAll` sees into it (the shared `createTestTree` helper of 15 listed tests) | `shadow_dom_basic` | (with the rows above) |
| The event path ignores `relatedTarget`; `composedPath()` shows closed shadow trees | `shadow_dom_basic` | `event-with-related-target` 18, `event-composed-path` 6, `capturing-and-bubbling…` 4, `event-post-dispatch` 4 |

## Milestones

| # | What | Where | Check | Status |
|---|---|---|---|---|
| **E112-M1** | Slottables are elements and text; `assignedNodes` / `assignedElements({ flatten })` (fallback, nested slots); `assignedSlot` is `null` for a closed tree; `attachShadow({ slotAssignment })`, `shadowRoot.slotAssignment`, `slot.assign(...)`. | `dom/src/lib.rs`, `js/src/dom/node.rs` | `slots_assign_flatten_and_signal_slotchange`; `slots` 26/26, `slots-fallback` 13/13, `imperative-slot-api` 15/16 | ✅ |
| **E112-M2** | `slotchange`: each mutation of a host's children, a shadow tree, a `slot` / `name` attribute, `assign()` or `attachShadow` reassigns the trees it touches and signals the slots whose assigned nodes changed (or whose fallback changed); the events fire in the mutation observer microtask, after the records. `ShadowRoot.onslotchange`. | `js/src/dom/observer.rs`, `html.js` | same test; `slotchange-event` 32/32, `slotchange` 17/17, `imperative-slot-api-slotchange` 13/13 | ✅ |
| **E112-M3** | `template.content` is a DocumentFragment out of the tree: the parser moves a template's children into it; serialization, `innerHTML`, deep clone and import carry it. | `dom/src/lib.rs`, `html/src/tree_builder.rs`, `js/src/dom/{node,members}.rs` | `template_content_is_a_fragment_out_of_the_tree` | ✅ |
| **E112-M4** | Event paths with `relatedTarget` (DOM §2.9): the path ends where the related target, retargeted, is the next parent; listeners see it retargeted; clearTargets (decided before the listeners) clears both. `composedPath()` hides closed trees (root-of-closed-tree / slot-in-closed-tree levels). | `js/src/dom/event.rs`, `interfaces.js` | `event-with-related-target` 18/18, `event-composed-path` 11/11, `capturing-and-bubbling…` 5/5, `event-post-dispatch` 15/16 | ✅ |
| **E112-M5** | Integration: the lists the milestones touch, against the baseline; HANDOFF. | docs | `shadow_dom_basic` 102 → 242; reftest `shadow-dom` 17 → 20; no loss in `css_css-shadow` (testharness, reftest), `css_shadow_basic`, `custom-elements`, `dom_basic`, `dom_parsing_basic`, `editing_basic`, `html_basic`, `dom_abort`, testdriver `shadow-dom`, `dom_events`, `uievents`, `pointerevents`, `editing` | ✅ |

Left: `document.createAttribute` (no `Attr` nodes: one `imperative-slot-api`
subtest); a target moved out of its shadow tree by a listener
(`event-post-dispatch`, one subtest).

**Epic 112 complete.**
