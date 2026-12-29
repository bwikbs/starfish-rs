# Roadmap — Epic 178: sliders that slide, and image maps

Both were found by Epic 177: a slider showed its value but could not be moved, and a click on an image map was a click
on the image.

| Milestone | What | Where | ✅ |
|---|---|---|---|
| **E178-M1** | `<input type=range>` follows the mouse, a finger, the arrow keys, Page Up, Page Down, Home and End, with `input` for each new value and `change` at the end. A press on the thumb moves nothing, one beside it does. A finger that goes the other way still scrolls the page. Vertical (`writing-mode`) and right-to-left sliders are painted and moved so. | `crates/dom/src/forms.rs`, `crates/paint/src/svg_hit.rs`, `crates/engine/src/shell.rs`, `touch.rs`, `crates/paint/src/native.rs` | ✅ |
| **E178-M2** | The `<area>` of an `<img usemap>` is what the pointer is over, what `elementFromPoint` gives, and a link: `rect`, `circle`, `poly`, `default`, with HTML's rules for a list of numbers. | `crates/dom/src/image_map.rs`, `crates/js/src/dom/geometry.rs` | ✅ |

## Not done

- The options of a `<datalist>` do not attract the thumb.
- Tab does not stop at an `<area>`: it has no box to show the focus on.
