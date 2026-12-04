# Roadmap — Epic 79: forms, typing and real-time scripts

The window dispatches `click`, but controls do nothing by default (a checkbox
does not toggle, nothing can be typed), and timers only ever drain inside an
event. This epic adds default actions, text entry, and a real-time script
clock.

Planned for concurrent implementation: M1 is the shared interface (landed
first: `Page::activate` / `insert_text` / `delete_backward` / `advance` stubs
and the `Page::mutate` helper); M2 (`paint`), M3 (`js`) and M4 (`cli`) touch
disjoint crates and run in parallel; M5 integrates.

| Milestone | Scope | Crates | Done-when | Status |
|-----------|-------|--------|-----------|--------|
| **E79-M1** | **Interface**: `Page::activate`, `Page::insert_text`, `Page::delete_backward`, `Page::advance` (stubs returning `false`) and the private `Page::mutate` helper that applies a host DOM mutation to the live session document and refreshes the render copy. | `paint` | compiles; existing tests unchanged | ✅ |
| **E79-M2** | **Default actions + text entry**: `activate` toggles a checkbox, selects a radio (clearing its group), forwards a `<label>` (`for` / wrapping) to its control; `insert_text` / `delete_backward` edit the value of text-like `<input>`s and `<textarea>`s (respecting `disabled` / `readonly` / `maxlength`). All through `Page::mutate`, so scripts see the new state. | `paint` | each action changes the rendered pixels and the DOM state scripts read (tested) | ✅ |
| **E79-M3** | **Real-time script clock + richer events**: `ScriptSession::advance(ms)` runs only the timers / `requestAnimationFrame` callbacks due within that much virtual time instead of draining to quiescence; a session-start option keeps post-load timers pending for it. `dispatch_event_with` carries event init fields (`key`, `data`, …) for `keydown` / `input`. | `js` | a `setInterval` counter advances step by step with `advance` (tested); `run_scripts` byte-identical | ✅ |
| **E79-M4** | **Shell input**: typed characters go to the focused text control (`insert_text` + `input` event), Backspace deletes, a click runs `activate` after an uncancelled `click` (+ `change`), keys stop scrolling while a text control has focus; each frame calls `Doc::advance(dt)` and re-renders when it reports a change. | `cli` | pure key-routing helpers unit-tested; typing shows in the window | ✅ |
| **E79-M5** | **Integration**: `Page::advance` → `ScriptSession::advance`; `load_live` starts sessions in real-time mode; example page. | `paint`, docs | a `setInterval` page updates over successive `advance` calls through `Page` (tested); `render` PNG byte-identical | ✅ |

## Non-goals (deferred)

- Caret / selection inside text controls (edits apply at the end of the value).
- `<select>` dropdowns, form submission, IME / dead keys.
- Mouse move/over/out events, drag and drop.
