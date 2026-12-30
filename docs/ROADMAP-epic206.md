# Roadmap — Epic 206: flexbox, its sides, baselines and widths

`start`, `left` and the like were taken for `flex-start`, so they went to the wrong side in a reversed container. `last baseline`
was the end, baselines in a column were the start, and `visibility: collapse` was `hidden`.

| Milestone | What | Where | ✅ |
|---|---|---|---|
| **E206-M1** | `start`, `end`, `left` and `right` are the sides of the writing mode or of the page, whatever `row-reverse` and `wrap-reverse` turn; `safe` shows the start of what overflows. Also for the place of `position: absolute` children. | `from_start`, `cross_side` in `flex.rs` | ✅ |
| **E206-M2** | Baselines are shared in rows and columns of every writing mode, the first and the last ones; items whose lines begin at the other side of the line share theirs there. What has none gets one from its border box, its middle for upright text. | `item_baseline`, `line_baseline` in `inline.rs`, `baseline_far` | ✅ |
| **E206-M3** | An image in a column is as wide as its flexed height makes it. | `layout_in_column` | ✅ |
| **E206-M4** | `visibility: collapse`: the item takes no room but in the cross size of its line. A script that sets or takes it makes a new layout, for ruby annotations as well. | `layout_flex`, `ComputedStyle::damage` | ✅ |
| **E206-M5** | A container is as wide as the flex bases of its items and the lines of a column that wraps ask for. A text field with `width: 100%` shrinks beside other items. A table is at least as wide as its content. A height in percent sees the `flex: 0 0 100px` of the item around it. | `by_basis`, `content_extent` in `intrinsic.rs`, `flex_item` | ✅ |
| **E206-M6** | The boxes that `align-content` moved in a block are not taken from the frame before and moved again. | `Reuse::children_of` | ✅ |

WPT: 25,732 of 27,433 → 25,851 of 27,552. 57 testharness tests and 62 reftests that were switched off are on again.

M6 was wrong before this epic. 80 random flex pages that scripts change found it: their partial layout is now the full one.
Three unit tests held `start` and `end` as `flex-start` and `flex-end` and were changed.

## Not done

- `flex-wrap: balance` (34 tests), `sideways-*` writing modes.
- The scroll range of a container that overflows to the left or the top (`row-reverse`, `wrap-reverse`).
- `safe end` and `safe right` are `safe flex-end`: they differ in a reversed container only.
- The gap beside a collapsed item stays. Items that grow into its room are laid out twice, so containers with a collapsed item that are nested many levels deep in growing items get slow.
- Intrinsic widths by the flex fraction (Flexbox §9.9.1): items that grow or shrink count with their content.
- `flex-basis: content` computes to `max-content`; `calc()` with a percentage in it does not keep the percentage.
- Baselines of a `<fieldset>` flex item, of the columns of a multi-column box and of clamped lines; the captions of a stretched table.
- Overflow that clips on one axis and scrolls on the other: both scroll, as CSS Overflow 3 says; a test of the flex minimum wants them apart.
