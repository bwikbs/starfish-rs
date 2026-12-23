# Roadmap — Epic 158: text as wide as in Chrome

The largest difference left on most pages (`docs/ROADMAP-epic151.md`, "Left") was the font: `serif`,
`sans-serif` and text without a font were DejaVu here, a tenth wider and a pixel higher than the
Liberation fonts Chrome takes for them on Linux. With the same fonts, what else differs shows.

## Milestones

| Milestone | What | Where | ✅ |
|---|---|---|---|
| **E158-M1** | The generic families are those of Chrome: `serif`, and any text without a font there is, Liberation Serif; `sans-serif` Liberation Sans; `system-ui` the font of the desktop. The name of an installed font is found in any case. | `paint/src/font.rs` | ✅ |
| **E158-M2** | Where letters of a word overlap, a pixel is painted once: text in a layer and a shadow without blur are as the text on the page. | `paint/src/raster.rs` | ✅ |
| **E158-M3** | Kerning goes over spaces and from one inline box to the next when the font is the same; in a canvas it does not go over spaces. | `layout/src/{measure,inline}.rs`, `paint/src/font.rs`, `js/src/dom/canvas.rs` | ✅ |
| **E158-M4** | Percentages of margins and paddings count as 0 for the width of a box that is as wide as its content (floats, `inline-block`, `position: absolute`, tables, flex and grid tracks). | `layout/src/{intrinsic,block,inline,grid}.rs` | ✅ |

## How it works

- **Fonts.** Liberation Sans is vendored with the others, so that what is rendered does not depend on what
  is installed; only `system-ui` (and `sans`, which fontconfig knows) does. DejaVu Sans is still the first
  fallback for a character the font does not have.
- **Kerning.** Lines are made of words, each shaped on its own. `TextMeasurer::kern` says what the pair at
  the ends of two of them (and the space between them) has, and `layout_inline` moves the second. Pairs
  are kept per font. A `bdi`, or a list marker, is an isolate: no kerning with what is around it.
- **Percentages.** To find its max-content width a box is laid out 100,000px wide, of which a padding of
  10% was 10,000px: a float with such a child took the whole line. `intrinsic::edge_base` is what those
  percentages are of; `contribution` leaves them out of what was laid out.

## Numbers

- The width and height of a line in 36 of 37 font families are those of Chrome (8 before).
- Of the 1,854 elements of 105 pages of `docs/examples`, 1,441 are where they are in Chrome and as large,
  to a pixel (742 before); 1,659 are as large (1,264 before).
- Of 131 boxes with percentages in floats, tables, grids and the like, 127 are as in Chrome.
- A page of 400,000 words takes as long as before (1.25 s).
- The WPT lists (`docs/WPT.md`): testdriver and testharness as before; reftests 8,523 → 8,519 of 8,967.
  Of the 16 lost ones 14 differ from their references in Chrome, too, with these fonts.

## Not done

- `font-family: emoji` is the color font in Chrome.
- The width of an inline box does not have the kerning of its last letter with a space after the box.
- Kerning between texts is for Latin, Greek and Cyrillic; Arabic letters do not join across boxes.
- Letters of two texts that overlap are painted one over the other.
- The vertical padding of a table cell in percent, and a flex item in a container as wide as its content
  whose text wraps for a padding in percent.
- Scrollbars take no room (Epic 138), where Chrome on a desktop keeps 15px: most of the elements that are
  still of another size are in a page or box that scrolls.
