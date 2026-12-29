# Roadmap — Epic 183: a flick goes on scrolling

The page stopped where the finger left the screen.

| Milestone | What | Where | ✅ |
|---|---|---|---|
| **E183-M1** | After a finger that was moving is up, the page or the scroller goes on as fast as the finger was in its last 0.1 s and slows down (by e in 0.325 s). It stops at the end, and when the user touches, clicks, turns the wheel or presses a key, or a script scrolls. The touch that stops it is no tap. `scrollend` of a scroller comes when it is still. | `crates/engine/src/touch.rs` | ✅ |

## Not done

- Pinch zoom.
- The numbers were chosen here and not compared with Chrome's curve.
- At the end of a scroller the rest does not go to what is around it.
- `scroll-snap` does not choose where it stops.
