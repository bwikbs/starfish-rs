# Roadmap — Epic 78: live scripts + keyboard (DOM events from the window)

Scripts run once at load and the JS context is dropped, so a page's `click`
handlers never fire in the window, and the keyboard can only scroll. This epic
keeps the script context alive behind the retained `Page` and adds keyboard
focus navigation.

Planned for concurrent implementation: M1 (`js`) and M2 (`paint` focus order +
`cli` keyboard) touch disjoint files and run in parallel; M3 integrates M1 into
`Page` and the shell.

| Milestone | Scope | Crates | Done-when | Status |
|-----------|-------|--------|-----------|--------|
| **E78-M1** | **`ScriptSession`**: the Boa context + shared document outlive script loading. `ScriptSession::start` does what `run_scripts` does today; `dispatch_event(target, type)` fires a bubbling, cancelable DOM event at an element (listeners + inline `on<type>` attribute handlers), drains microtasks/timers, and reports `defaultPrevented` plus console/errors. `run_scripts` becomes start + finish (byte-identical). | `js` | a `click` listener registered at load runs on a later `dispatch_event` and mutates the document (tested) | ✅ |
| **E78-M2** | **Keyboard focus**: `Page::next_focusable(current, reverse)` (document order over links / form controls / `[tabindex]`, skipping `tabindex<0` and disabled); the shell moves focus with Tab / Shift+Tab, scrolls the focused element into view, and Enter follows a focused link. | `paint`, `cli` | focus order unit-tested; Tab cycles focus in the window | ✅ |
| **E78-M3** | **Integration**: `Page` owns a `ScriptSession`; `Page::dispatch_event` forwards to it; the shell dispatches `click` before following a link (honouring `preventDefault`) and re-renders after handlers mutate the DOM. | `paint`, `cli` | a button whose `onclick` changes the DOM repaints differently through `Page` (tested); `render` PNG byte-identical | ✅ |

## Non-goals (deferred)

- Timers that fire after load in real time (`setTimeout`/`requestAnimationFrame`
  still drain to quiescence inside each `start`/`dispatch_event`).
- Mouse move/over/out, key, input, scroll and resize events; text entry.
- Capture phase details beyond what the existing `dispatchEvent` supports.
