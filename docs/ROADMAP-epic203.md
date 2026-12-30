# Roadmap — Epic 203: alignment outside of grids and flex containers

`inset: 0; place-self: center` left an absolutely positioned box as large as its containing block, and blocks did not heed
`justify-self` and `align-content` at all.

| Milestone | What | Where | ✅ |
|---|---|---|---|
| **E203-M1** | `align-self` and `justify-self` of an absolutely positioned box between two insets: it is as large as its content and put where they say. One that does not fit takes the room outside of the insets, then keeps its start; `safe` and `unsafe` are told apart. | `Align::{of, place}`, `layout_abs_box` in `crates/layout/src/block.rs`, `Axes` in `grid.rs` | ✅ |
| **E203-M2** | `justify-self` of blocks in a block container, and `justify-items` of that: an `auto` width is that of the content. Also across writing modes, where `stretch` fills. | `Align::in_flow`, `justify_in` in `crates/layout/src/block.rs` | ✅ |
| **E203-M3** | `align-content` of block containers. It makes them hold their floats and margins; what does not fit stays at the start but for `unsafe`; a box that columns cut is not moved. | `content_shift` in `crates/layout/src/block.rs`, `independent` in `margins.rs` | ✅ |
| **E203-M4** | A negative `row-gap` or `column-gap` is invalid; `place-content: first baseline` gives `justify-content: start`; `align-content: baseline` is a value. | `crates/style/src/properties.rs`, `shorthands.rs` | ✅ |

WPT: 25,454 of 27,157 → 25,574 of 27,275. 102 testharness tests and 16 reftests that were switched off are on again, two
reftests more pass.

## Not done

- `align-content` in table cells, blocks of vertical lines and multi-column boxes with `contain: size`.
- A box with a `position-area` is not aligned in it by `align-self` and `justify-self`.
- `justify-items: legacy`.
- `stretch` of absolutely positioned tables, and an `aspect-ratio` with one axis stretched and the other not.
- `safe` with `self-start`, `self-end`, `left` and `right` in grids and flex containers.
- `gap: 10px -10px` takes the first value; it is invalid.
