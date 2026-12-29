# Roadmap — Epic 177: fingers, a pen and the other buttons

Pages could be used with the main button of a mouse only. Now a host can pass on fingers, a pen, and the right and the
middle button.

| Milestone | What | Where | ✅ |
|---|---|---|---|
| **E177-M1** | Pointers with their own `pointerId`. A capture begins and ends with the next event of the pointer, and the pointer then really is where the capturing element is: `:hover`, `pointerover`, `pointerenter` and `click` follow it. A second button is a `pointermove`. The mouse event goes to what is left of the way if the pointer event's listener removed its target. `movementX`, `movementY`. | `crates/js` (`dom/view.rs`, `lib.rs`), `crates/engine/src/shell.rs` | ✅ |
| **E177-M2** | Fingers: implicit capture, scrolling as `touch-action` and the page allow, `pointercancel` when that starts, a tap as `mousemove`, `mousedown`, `mouseup` and `click`, a long press as `contextmenu`. `touch-action` is a computed value. `scrollend` after the user scrolls an element. | `crates/engine/src/touch.rs`, `crates/style/src/touch_action.rs` | ✅ |
| **E177-M3** | `Touch`, `TouchList`, `TouchEvent`, `touchstart` … `touchcancel`; they can be cancelled only if a listener that is not passive is there. `ontouchstart` and `maxTouchPoints` tell of a touch screen only when the host says there is one. | `crates/js` (`dom/interfaces.js`, `dom/event.rs`, `dom/handler.rs`) | ✅ |
| **E177-M4** | The right button (`contextmenu`, `auxclick`), the middle one (`auxclick`), a pen. | `crates/engine/src/shell.rs`, `crates/cli/src/window.rs` | ✅ |
| **E177-M5** | For hosts: `WebView::touch`, `other_button`, `pen`, `set_touch_screen`; the same in C but for the pen; `Input.dispatchTouchEvent` and `Emulation.setTouchEmulationEnabled` in the DevTools protocol; all of them in the WPT driver. | `crates/engine/src/webview.rs`, `crates/capi`, `crates/cdp`, `tools/wpt/testdriver-vendor.js` | ✅ |

## Measured

WPT, tests that pass:

| List (`testdriver`) | Epic 176 | now |
|---|---|---|
| `pointerevents` | 44 / 229 | 144 / 229 |
| `dom_events` | 54 / 98 | 75 / 98 |
| `uievents` | 31 / 52 | 35 / 52 |

## Not done

- Scrolling that goes on after the finger is up, and zooming with two fingers. One finger scrolls the page up and down
  only, as the page has no offset to the side.
- `starfish window` has no touch screen and no pen: `minifb` does not report them.
- `getCoalescedEvents`, `getPredictedEvents`, `pointerrawupdate`.
- An element that was taken out and put back in counts as one the pointer never left.
- A capture in a frame inside a frame does not hold outside of it.
- Found on the way: a drag does not move the thumb of `<input type=range>`, and the pointer is over the `<img>`, not over
  the `<area>`, of an image map.
