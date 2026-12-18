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
| **E110-M3** | `execCommand`: `beforeinput` / `input` for every supported command; the event target is the editing host of the selection. | `js/src/dom/editing.rs` | `editing_basic` up, no loss | ⬜ |
| **E110-M4** | `encodeInto` into shared and detached buffers. | `js` | `encoding_api` up | ⬜ |
| **E110-M5** | CSS parsing: `clip-path`, `justify-items`, `box-shadow` validity. | `style` | `css_*` lists up, no loss | ⬜ |
| **E110-M6** | Integration: the lists touched, again; docs. | docs | numbers recorded | ⬜ |
