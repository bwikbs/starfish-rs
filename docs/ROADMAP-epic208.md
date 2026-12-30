# Roadmap — Epic 208: vertical writing modes

Vertical text was laid out by a few special cases in the block and inline code: no floats, tables, columns, margins that
collapse, `text-align`, `vertical-align` or decorated inline boxes, and `sideways-rl` and `sideways-lr` were not known.

Now a box with vertical lines is laid out in a *frame* (`layout/src/turn.rs`): the page is turned so that its lines go from the
left to the right, one below the other, and the styles in it are turned as well. The code for horizontal lines does the rest,
and the boxes are turned back when it is done. The special cases are gone.

| Milestone | What | Where | ✅ |
|---|---|---|---|
| **E208-M1** | `sideways-rl` and `sideways-lr`. | `WritingMode` in `style/src/computed.rs` | ✅ |
| **E208-M2** | Blocks, lines, floats, tables, columns, grids and positioned boxes in vertical writing modes. A subgrid whose lines cross those of its grid takes the tracks of the other axis. The page takes the writing mode of `<body>`. An inline box with other lines than its parent is an `inline-block`. | `turn.rs`, `layout_turned` in `block.rs`, `with_lines_of` and `map_styles` in `style/src/lib.rs`, `finish_writing_mode` in `cascade.rs` | ✅ |
| **E208-M3** | Bidirectional text: a paragraph goes on over its lines, each one of `unicode-bidi: plaintext` has its own direction, `bidi-override` holds in anonymous boxes, and letters keep their marks when they are turned. Vertical lines have a central baseline. | `bidi.rs`, `Aligner` in `inline.rs` | ✅ |
| **E208-M4** | Boxes whose lines cross those around them: they fit their content, at most the containing block, the scroll container or the window; percentages of margins and paddings; `vertical-align` in such cells. | `layout_turned`, `set_edges` in `block.rs`, `room` in `cache.rs` | ✅ |
| **E208-M5** | Text of `sideways-lr` goes up; underlines skip ink in sideways text; upright text goes down also in rtl; the default margins of the UA sheet are logical. | `vertical_turn` in `paint/src/display.rs`, `lines_direction` in `computed.rs`, `ua.rs` | ✅ |

Flex containers map their axes themselves, as before, and are laid out as they are on the page; so are replaced boxes.

WPT: 25,933 of 27,639 → 26,475 of 28,161. 522 tests that were switched off (32 testharness, 490 reftests) are on again, and 21 that failed pass.

`css-writing-modes/mongolian-orientation-002` passed before by accident and is recorded as failing: `mixed` text is centred in
its line and `sideways` text stands on the alphabetic baseline, so with a fallback font that is higher than the first one (no
Mongolian font of that name is installed here) the two are 8 px apart in their lines.

## Found on the way

- What a script scrolled to past the root box of an `overflow: hidden` page was not painted.
- `scrollHeight` of a vertical scroll container left out the end margin of a box that is as long as its lines.

## Not done

- `text-combine-upright` (it is parsed; no layout), `initial-letter`, `text-box-trim`, `alignment-baseline` in vertical lines.
- Baseline alignment along the rows of a grid, which items with crossing lines have.
- Upright letters inside mixed text do not go from the left to the right (`direction-upright-*`).
- A box that asks for an anchor is sized as it is on the page.
- An item in a subgrid that crosses its grid does not size the tracks of the grid by itself, only the subgrid as a whole does.
- Backgrounds of `<col>` and `<colgroup>` are not painted in any writing mode (`table-progression-*-002`, `css-break/table/table-col-*`).
- In any writing mode, an absolutely positioned box in a `position: relative` inline box of several lines is painted below the
  lines after it, and boxes of the top layer have their static position in the page instead of at its corner
  (`css-position/static-position`).
- `<object>` that shows an HTML document (`abs-pos-non-replaced-icb-*`).
