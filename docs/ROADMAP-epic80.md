# Roadmap — Epic 80: a testable shell + form fidelity

Epics 75–79 built an interactive window, but its event loop is only smoke-tested
("the window stays open"): clicks, keys and drags were never exercised by a
test. Scripts also cannot read `input.value` / `.checked`, and key events carry
no key. This epic makes the shell headlessly testable and closes those gaps.

Planned for concurrent implementation: M1 (`js`), M2 (`paint`) and M3 (`cli`)
touch disjoint crates and run in parallel; M4 integrates on top of all three.

| Milestone | Scope | Crates | Done-when | Status |
|-----------|-------|--------|-----------|--------|
| **E80-M1** | **Form IDL properties**: `input.value` / `.checked` / `.disabled` / `.type` / `.name` / `.placeholder`, `textarea.value`, reflecting the same DOM state the renderer reads (attributes; textarea text), get + set. `performance.now()` on the virtual script clock. | `js` | scripts read and write control state; a write repaints (tested) | ✅ |
| **E80-M2** | **Page event detail**: `Page::dispatch_event_with(node, type, init)` (key / data fields) and `Page::text_control(node)` (is `node` an editable single-line / multi-line text control). | `paint` | a `keydown` listener sees `event.key` through `Page` (tested) | ✅ |
| **E80-M3** | **Headless shell**: split `window::run` into a pure `Shell` state machine (`Input` in → frame buffer + title/cursor out) and a thin minifb adapter; drive it in tests with a real `Page`: link click, back/forward, fragment jump, wheel + key scrolling, thumb drag, Tab + Enter, checkbox click, typing, timers. No behaviour change. | `cli` | the listed interactions are covered by tests that run without a display | ⬜ |
| **E80-M4** | **Integration**: keys reach scripts with `key` (`keydown` / `keyup`), Enter inserts a newline in a `<textarea>`, arrows / Home / End stop scrolling the page while a text control is focused; all through the headless shell tests. | `cli` | covered by shell tests | ⬜ |

## Non-goals (deferred)

- Caret / selection, `<select>` dropdowns, form submission, IME.
- Mouse move/over/out/down/up events to scripts.
