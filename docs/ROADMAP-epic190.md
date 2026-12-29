# Roadmap — Epic 190: every move of the pointer

What a page that draws reads of the pointer was missing, and no WPT test said so: the `https` ones with a driver
could not load.

| Milestone | What | Where | ✅ |
|---|---|---|---|
| **E190-M1** | WPT tests with a driver load over `https` (28 tests, all failed before they ran). | `crates/cli/src/wpt/testdriver.rs` | ✅ |
| **E190-M2** | `getCoalescedEvents()` and `getPredictedEvents()`, and the members of `PointerEventInit` for them. | `crates/js/src/dom/interfaces.js` | ✅ |
| **E190-M3** | `pointerrawupdate` before each `pointermove`, in secure contexts, if a listener is on its way. What the listener does (a capture, a removed element) counts for the `pointermove`. | `crates/js/src/lib.rs`, `crates/engine/src/shell.rs`, `touch.rs` | ✅ |
| **E190-M4** | `isSecureContext` of a frame: that of the page for `about:blank` and `srcdoc`, and never more than the page's. | `crates/js/src/globals.rs`, `frames.rs` | ✅ |
| **E190-M5** | An event of the browser that a page sends again has `isTrusted` false. | `crates/js/src/dom/event.rs` | ✅ |
| **E190-M6** | A script that waits in a loop for `performance.now()` goes on; it waited for ever, as the clock stands while a script runs. After 10,000 reads each one moves it by 1 ms. | `crates/js/src/dom/timer.rs` | ✅ |

WPT: 15 of the 28 `https` tests with a driver pass (0 before).

## Not done

- The list has one event, as the engine makes one of each move it hears of; a window tells it one a frame. Nothing is predicted.
- A paste in an editing host is `insertText`, without a `dataTransfer`; the clipboard has no HTML.
- `mouseover` and `mouseenter` come before `pointerrawupdate`, not after it.
- A `pointerrawupdate` listener that removes the frame it is in: the page gets no `pointermove` for that move.
- Pointer lock.
