# Epic 236: counter styles, counters and the markers of lists

`css-counter-styles`, `css-lists`, `css-content` and the `::marker` tests of `css-pseudo`: 303 reftests and 24 testharness files that were switched off. There was no `@counter-style`, a list had nine styles, and counters were a part of the cascade.

## How

| | |
|---|---|
| M1 | `css/src/counter_style.rs` reads `@counter-style`; `style/src/counter_style.rs` makes the text of a number. The predefined styles are rules, too (`counter_styles.css`), but for the long CJK ones, `ethiopic-numeric` and the `disclosure-*` triangles. Names belong to a tree, as those of `@keyframes` do. `symbols()` is a style without a name. |
| M2 | `style/src/counters.rs`: counters are no longer threaded through the cascade. `content` keeps its parts (`ContentParts`), and one walk over the styled tree in the order of the boxes fills in the texts after the styles are known (`fill_in`), also after a change. The same walk numbers the list items (`list_numbers`). `reversed()` needs a second walk, for where it begins. `ol[start]`, `ol[reversed]` and `li[value]` are presentational hints for `counter-reset` and `counter-set`. |
| M3 | `specified_list()`: what is valid in `content`, `counter-*` and `list-style*`, and the text a script gets back. `CSSCounterStyleRule`. |
| M4 | `::marker` starts from `marker_base()` (`unicode-bidi: isolate`, `tabular-nums`, no `text-transform` and no `text-indent`) and takes only the properties it has. It can be animated without a rule for it. |
| M5 | A marker is an isolate (`bidi.rs`), so its parts come in the right order from right to left. Arabic digits without a letter beside them are shaped from left to right. |
| M6 | A marker beside a flex box, a grid, a table, another item or a box that scrolls hangs on the first baseline in there (`hang_marker`). `::before` and `::after` can be list items, and an item can be `inline`, `inline flow-root` or `flow-root`. |
| M7 | An image as `content` of `::marker`. A line from right to left that is too long goes over the left edge, not the right one. |

WPT: 34,767 of 36,336 → 35,056 of 36,621. The new versions of the counter tests (wpt #65460) were run apart from that, and pass.

## Not done

- The markers' `tabular-nums` applies only where a `::marker` rule matches: an entry for each item would cost memory in every list. Seen only with a font whose digits have several widths.
- An image among strings in `content` is not shown, nor is a gradient alone, nor `content` on the root element. The alternative text of a broken image in `content` of an element is not shown.
- Images in `symbols`, `prefix` and `suffix` are invalid. `speak-as` is read but does nothing.
- `::before::marker` cannot be styled.
- The text of an inside marker is one word: it does not break inside.
- `counter(x, none)` is taken as before (CSS 2), though a script may not set it by CSS Lists 3.
- `-webkit-text-fill-color` is not painted, `text-combine-upright` is not laid out.
- A counter made by a sibling is seen also when an ancestor has one of that name, as CSS Lists 3 says again (the CSSWG took its other decision back, csswg-drafts #5477) and as WPT tests since 2026-11-19 (wpt #65460). The checkout is of June: its `counter-00[1-3]`, `counters-00[1-4]`, `counters-scope-*` and `foo-counter-reversed-00[79]*` want the other way and fail; the new versions pass. The `list-item` counter stays with the outer list, as in Chrome.
- `calc()` in a descriptor of `@counter-style` is plain numbers only: `descriptor-calc` has `sign(100em - 1px)`. It passed before because neither it nor its reference did anything.
- `css-text/white-space/trailing-space-and-text-alignment-rtl-004` passed by accident: a line too long from right to left was placed from the left, in the reference too. That is right now, and the two are different.
