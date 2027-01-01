# Roadmap — Epic 225: scroll-state container queries

`@container scroll-state(…)` (CSS Conditional 5 §5.3) styles what is in a sticky box that is stuck, in a scroll container that has more to show, or in one that was scrolled one way or the other.

| Milestone | What | Where | ✅ |
|---|---|---|---|
| **E225-M1** | `container-type` takes `scroll-state`, alone or beside `size` or `inline-size`; alone it neither contains the size nor makes a formatting context. `scroll-state(stuck)`, `(scrollable)` and `(scrolled)` with the sides (also by the lines and blocks of the container), the axes and `none`. What the styles take the containers for holds the sizes and the scroll states; scripts and frames settle both in the same passes, at most two for the scrolling. | `css/src/container.rs`; `style/src/container.rs` (`Containers`, `ScrollState`); `layout/src/containers.rs`; `shown.rs`; `Page::render_styled` | ✅ |
| **E225-M2** | The last way something was scrolled, on each axis: by the user, or by `scrollBy()`; not by `scrollTo()` and `scrollTop`. A page that asks is styled and painted again when it is scrolled; others are not. | `Document::scrolled_by`; `view.js`; `Page::{set_view, scroll_by}` | ✅ |

WPT: 30,411 of 32,000 → 30,447 of 32,041 (41 tests of `css-conditional` switched on).

## Not done

- `scroll-state(snapped)` is an unknown condition: only the direct children of a scroll container snap, the window does not, nor does anything that a script scrolls. It comes with an epic for scroll snapping.
- A page's own styles can unstick a box that they ask about. Browsers turn from one to the other with each frame; here the second pass holds. The two tentative tests of the time a script sees a new state (`stuck-snapshot*`) want the state of the last frame; here it is the one of now.
- Keys scroll the window only, not the scroll container that has the focus (4 tests). Home, End and a link to a fragment are taken for a way the window was scrolled.
- `getComputedStyle(element, '::after')` of a pseudo-element without `content` answers as the element (2 tests).
- `var()` in a feature (1 test, which also wants these features outside of `scroll-state()`).
- The direction the window of an `<iframe>` was scrolled by the user.
