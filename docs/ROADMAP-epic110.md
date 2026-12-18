# Roadmap — Epic 110: the DOM, editing and parsing gaps left after Epic 109

Runs after Epic 109. Same method: the failing subtests of the E108-M6
baseline (`tests/wpt/baseline/`) grouped by the behavior they need, each
fixed once in the shared code. The clusters Epic 109 closed are left out.

## Where it stands

| Cluster | List | Failing subtests (baseline) |
|---|---|---|
| No `ProcessingInstruction` node (`createProcessingInstruction` is not a function; 26 tests of `dom/` use it) | `dom_basic` | `Node-textContent` 39, others |
| No `Range.createContextualFragment` | `dom_parsing_basic` | 34 |
| `execCommand` fires `input` only for the commands it does (`backColor`, `createLink`, … fire none) | `editing_basic` | `editing/event` 76, `input-events-exec-command` 64, `exec-command-without-editable-element` 35 |
| `TextEncoder.encodeInto` into a `SharedArrayBuffer` (no constructor) or a detached buffer | `encoding_api` | 55 |
| CSS values a declaration accepts that it should not (and the reverse) | `css_css-masking`, `css_css-align`, `css_css-backgrounds` | `clip-path-invalid` 48, `parse-justify-items` 32, `box-shadow-valid` 29 |

## Milestones

| # | What | Where | Check | Status |
|---|---|---|---|---|
| **E110-M1** | `ProcessingInstruction`: a node kind, `createProcessingInstruction`, `target` / `data`, serialization, clone, `textContent` / `nodeValue`. | `dom`, `html/src/xml.rs` (XML `<?…?>` become nodes), `js/src/dom` | `processing_instructions_are_character_data`; `dom_basic` 1,346 → 1,399, `html_basic` +1, no loss | ✅ |
| **E110-M2** | `Range.createContextualFragment` (fragment parsing in the range's context; scripts in it run when inserted). | `js/src/dom/range.rs` | `contextual_fragments_parse_in_context_and_run_scripts_when_inserted`; `dom_parsing_basic` 40 → 74, no loss | ✅ |
| **E110-M3** | `execCommand` does (and fires `input` for) `strikeThrough`, `subscript`, `superscript`, `createLink`, `unlink`, `insertHorizontalRule`, `insertImage`. The other commands (colors, fonts, lists, indent, justify, `insertHTML`, undo) stay unsupported: an `input` without the edit would lie. | `dom/src/editing.rs`, `js/src/dom/editing.rs` | `links_and_inserted_elements`; `editing_basic` 382 → 451, testdriver `editing` 6,446, no loss | ✅ |
| **E110-M4** | A transferred `ArrayBuffer` (`postMessage`, `structuredClone`) is detached at the sender; a detached one in a transfer list is a `DataCloneError`. Shared buffers need `WebAssembly.Memory` (not here). | `js/src/dom/message.{js,rs}` | `transferred_buffers_are_detached`; `encodeInto` 57/111, no loss in `encoding_api`, `html_postmessage`, `webmessaging_channel`, `worker` | ✅ |
| **E110-M5** | CSS values: an invalid `clip-path` changes nothing (so it is dropped); `box-shadow` is written color, lengths (`0px`), `inset`; a math function must have the property's type (times for `*-delay` / `*-duration`, lengths for border widths; `starfish_css::math_types`). `justify-items` left: it already passed. | `style/src/properties.rs`, `css/src/math.rs`, `js/src/dom/style.rs` | `style_values_are_typed_and_ordered`; `css_css-masking` 37 → 73, `css_css-backgrounds` 213 → 242, `css_css-values` 878 → 900, no new loss | ✅ |
| **E110-M6** | Integration: each milestone reran the lists it touched against the E108-M6 baseline (numbers in its row); HANDOFF. | docs | `dom_basic` 1,276 → 1,399, `dom_parsing_basic` 40 → 74, `editing_basic` 382 → 451, `css_css-masking` 37 → 73, `css_css-backgrounds` 213 → 242, `css_css-values` 717 → 900 | ✅ |

**Epic 110 complete.**
