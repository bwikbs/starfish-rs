# Roadmap — Epic 221: the size `stretch`

`stretch` (and its old names `-webkit-fill-available` and `-moz-available`) as a width, a height, a limit of them or a `flex-basis` makes the margin box of an element fill its containing block (CSS Sizing 4 §6.1).

| Milestone | What | Where | ✅ |
|---|---|---|---|
| **E221-M1** | The attribute `transform-origin` of SVG elements. | `attributes` in `style/src/svg.rs` | ✅ |
| **E221-M2** | For layout `stretch` is `calc(100% - what is around the content)`, so that it does all a percentage does: without a height to fill it is `auto`. A margin that can meet that of the block around it is not counted. | `style/src/stretch.rs` | ✅ |
| **E221-M3** | What that showed to be wrong for a `calc()` with a percentage: heights of images and form controls took it of the width; a limit counted without a height to take it of; rows and columns of a grid counted it as known; a flex item's minimum. And a box with `min-height: 100%` had the margins over and under it meet. | `drop_percent`, `clamp_height`, `item_widths`, `leading_at` | ✅ |
| **E221-M4** | An absolute box fills up to its insets, or from its static position to the far edge. A flex item fills its line across. | `LayoutBox::fill` | ✅ |
| **E221-M5** | `min-content`, `max-content` and `fit-content` as a size or a limit of an image. | `replaced_size` in `layout/src/inline.rs` | ✅ |

WPT: 29,910 of 31,511 → 30,090 of 31,691. 180 tests are switched on.

## Not done

- Beside a float, a limit of `stretch`, or an image so wide, is as wide as without the float (`bfc-next-to-float-2`, `replaced-next-to-float-*`).
- In quirks mode `<html>` and `<body>` do not fill the window (`stretch-quirk-*`).
- A box with `clear` whose margin meets that of its parent (`block-height-005`).
- For `height: stretch`, percentages in the margins and padding over and under the box are taken off as parts of the height, not of the width.
