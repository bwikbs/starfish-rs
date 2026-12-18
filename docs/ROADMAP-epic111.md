# Roadmap — Epic 111: parser, collection, reaction and animation gaps left after Epic 110

Runs after Epic 110. Same method: the failing subtests of the E108-M6
baseline (`tests/wpt/baseline/`) grouped by the behavior they need, each
fixed once in the shared code.

## Where it stands

| Cluster | List | Failing subtests (baseline) |
|---|---|---|
| `<?xml …?>` in an HTML document is not a bogus comment (the tokenizer drops it) | `html_basic` (`html/syntax/xmldecl`) | ~650 |
| No `document.all` / `HTMLAllCollection` | `html_allcollection` | 40 |
| `id` / `className` / `slot` / `toggleAttribute` fire no `attributeChangedCallback`; the callback gets no namespace argument | `custom-elements` | `reactions/Element` 34 |
| No "remove replaced animations" (`replaceState` stays `active`, no `remove` event) | `web-animations_api` | `update-and-send-events-replacement` 41 |

## Milestones

| # | What | Where | Check | Status |
|---|---|---|---|---|
| **E111-M1** | `<?…>` is a bogus comment whose data starts with the `?` (HTML §13.2.5.6). | `html/src/tokenizer.rs` | `xml_declaration_is_a_bogus_comment`; `html_basic` 2,128 → 2,782, no loss | ✅ |
| **E111-M2** | `document.all`: indexed, named (`id`, or `name` on the elements that have one), callable; `item` / `namedItem`; a name matching several gives a collection. Not falsy (`[[IsHTMLDDA]]` needs the engine). | `js/src/dom/interfaces.js` | `document_all_is_indexed_named_and_callable`; `html_allcollection` 1 → 40, no loss | ✅ |
| **E111-M3** | Reflected attribute writes (`id`, `className`, `slot`, `toggleAttribute`, the html.js reflections through `write_attr`) enqueue `attributeChangedCallback(name, old, new, namespace)`. `setAttributeNode` left: no live `Attr` nodes. | `js/src/dom/{node,custom_elements}.rs`, `html.js` | `custom-elements` 49 → 64, `reactions/Element` 13 → 27, no loss | ✅ |
| **E111-M4** | Web Animations §5.5: a finished, filling script animation whose properties later finished ones on its target all cover is removed (not applied, not listed, a `remove` event after the finish events); `persist()` brings it back. Properties compared by name (no shorthand / logical expansion). | `js/src/dom/animation.js` | `a_covered_finished_animation_is_removed`; `web-animations_api` 1,040 → 1,076, no loss | ✅ |
| **E111-M5** | Integration: the lists each milestone touched, rerun against the E108-M6 baseline; HANDOFF. | docs | `html_basic`, `html_allcollection`, `html_iframe`, `html_details`, `custom-elements`, `dom_basic`, `shadow_dom_basic`, `dom_parsing_basic`, `editing_basic`, the animation lists: no loss | ✅ |

Left out: `window-properties` (45): the Window members must be accessors and
operations on `Window.prototype` (unforgeable ones own accessors) rather
than own data properties of the global; that is a rework of how the global
is built, not a gap.

**Epic 111 complete.**
