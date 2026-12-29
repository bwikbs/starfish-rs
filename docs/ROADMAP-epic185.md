# Roadmap — Epic 185: pinch zoom

Two fingers on the screen scrolled the page, each by itself.

| Milestone | What | Where | ✅ |
|---|---|---|---|
| **E185-M1** | Two fingers that go apart or together zoom the window, up to 4 times as in Chrome, and move it; what is between them stays there. `touch-action` and `preventDefault()` forbid it. | `crates/engine/src/zoom.rs`, `touch.rs` | ✅ |
| **E185-M2** | One finger, a fling, the wheel and the keys move the zoomed window first, then scroll the page. Presses go where they look to go. | `crates/engine/src/touch.rs`, `shell.rs` | ✅ |
| **E185-M3** | `visualViewport` says what is shown, with its `resize` and `scroll` events; so do `Page.getLayoutMetrics` and `WebView::zoom`. | `crates/js/src/dom/view.js`, `crates/cdp/src/page.rs` | ✅ |

## Not done

- The pixels are made larger, so zoomed text is soft. The rasteriser has no scale of its own yet.
- An element that gets the focus, or `scrollIntoView()`, scrolls the page but does not move the zoomed window to it.
- `<meta name=viewport>` is not read, as in Chrome on a desktop: `user-scalable=no` forbids nothing.
- Zooming by double tap or by Ctrl and the wheel.
