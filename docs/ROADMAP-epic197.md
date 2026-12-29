# Roadmap — Epic 197: the page scrolls sideways

What was to the right of the window could not be seen: the wheel, the keys and scripts scrolled the page up and down only.

| Milestone | What | Where | ✅ |
|---|---|---|---|
| **E197-M1** | A page wider than the window scrolls sideways: by the wheel (also with Shift), the arrow keys, a finger, the thumb at the bottom, the focus and scripts. Not past what `overflow-x: hidden` or `clip` on the root or the body cuts off. | `Page::scroll_x`, `Page::on_page` in `crates/paint/src/lib.rs`; `Shell::left` in `crates/engine/src/shell.rs`; `page_extent` in `crates/layout/src/lib.rs`; `HostRequest::Scroll(x, y)` | ✅ |
| **E197-M2** | The wheel and a finger scroll what the element under them is in, not what it only covers. | `Page::within` | ✅ |

The page is painted from the column at the left of the window on, and the boxes in `PageInfo` are as far to the left: the
shell has points in the window sideways and points of the page downwards. `Page::on_page` turns the one into the other.

WPT: 14,809 → 14,829 of 16,572, no regressions.

## Not done

- A frame scrolls up and down only, by the user.
- A page that starts at the right (`direction: rtl`) does not scroll to what is left of it.
- A link to a place in the page scrolls down to it, not sideways.
- Back and forward bring back how far down a page was scrolled, not how far to the right.
- Every step sideways paints the rows around the window again; the layout is kept.
- The screenshot of a whole page is as wide as the window.
