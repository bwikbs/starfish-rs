# Roadmap — Epic 159: controls and inline boxes as in Chrome

With the fonts of Chrome (Epic 158) the boxes of the example pages could be compared one by one. What was
left were form controls, the spaces at the ends of inline boxes, and lines from right to left.

## Milestones

| Milestone | What | Where | ✅ |
|---|---|---|---|
| **E159-M1** | Form controls have the sizes of Chrome's, with any font, padding, border and `box-sizing`; disabled ones its colours. | `style/src/{ua,cascade}.rs`, `layout/src/inline.rs` | ✅ |
| **E159-M2** | A space belongs to the inline box it is written in: it is in the box's rectangles, background and underline. | `layout/src/{inline,rects}.rs`, `paint/src/decoration.rs` | ✅ |
| **E159-M3** | The bidi algorithm works on whole lines: images, controls and boxes with borders in them, isolates, overrides, `unicode-bidi: plaintext`, mirrored brackets. | `layout/src/bidi.rs` | ✅ |
| **E159-M4** | Controls look as Chrome's: rounded 1px boxes, blue marks, `accent-color`, bars, date fields as they are read. | `paint/src/native.rs`, `paint/src/display.rs` | ✅ |

## How it works

- **Spaces.** A line is made of words; `PlacedItem::space_from` is the element of the space before one. A
  box that starts or ends with a space has it in `LayoutBox::space`, and `rects.rs` adds it.
- **Bidi.** `Bidi::reorder` takes the items of a line, finds their levels with the controls that
  `direction` and `unicode-bidi` stand for, cuts words where the level changes, and puts the edges of
  inline boxes around what is in them. Lines with nothing from right to left are left alone.
- **Looks.** A control has the native look until the page gives it a background or border
  (`appearance_fallback`) or `appearance: none`. A drop-down with a border of its own is a gray square one.

## Numbers

- Of the 1,908 elements of the pages of `docs/examples`, 1,691 are where they are in Chrome and as large,
  to a pixel (1,652 before); 1,827 are as large (1,798 before).
- A page of 100,000 words takes as long as before (2.6 s; from right to left 2.7 s).
  So does a line of 8,000 boxes (0.6 s).
- 24 library apps behave as before.
- The WPT lists (`docs/WPT.md`): reftests 8,519 → 8,535 of 8,967; testdriver as before; testharness one
  less, see below.

## Not done

- A native checkbox or radio button with a border has 0 as its computed `border-width`, where it is the
  declared one (`css/cssom/resolved-border-width.html`).
- The computed `appearance` of a drop-down with `menulist-button` is `auto`.
- The grip of a `textarea`: `resize` is not computed.
- `unicode-bidi` of pseudo-elements; the paragraphs of a `plaintext` block that `<br>` parts have one
  direction.
- The box of an image that is not found: Chrome has 16×16 or the `alt` text.
- `ruby` and `rt` boxes, `line-break` of Chinese and Japanese, small capitals and multi-column boxes
  differ in size still; so do SVG shapes in `getBoundingClientRect`.
- Scrollbars take no room (Epic 138).
