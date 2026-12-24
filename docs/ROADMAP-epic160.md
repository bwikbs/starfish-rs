# Roadmap — Epic 160: missing images and the text of SVG

The boxes that still differed from Chrome's after Epic 159 led to two things pages show often: images
that did not load, and the text in charts.

## Milestones

| Milestone | What | Where | ✅ |
|---|---|---|---|
| **E160-M1** | An `<img>` without its picture is laid out as in Chrome: an icon and its `alt` (or `title`) as text that wraps, in the size it has where that counts. One smaller than 18px shows nothing. | `layout/src/boxtree.rs`, `paint/src/native.rs` | ✅ |
| **E160-M2** | `getBBox()`, `getBoundingClientRect()`, `getTotalLength()` of an SVG shape go by its style: `cx`, `r`, `d` … from CSS, percentages, units. | `paint/src/smil.rs`, `js/src/dom/svg.rs` | ✅ |
| **E160-M3** | SVG text: `x`, `y`, `dx`, `dy` and `rotate` lists, a `<tspan>` with a font and paint of its own, an anchor for each line, white space, `textLength`, `dominant-baseline`, `baseline-shift`, `letter-spacing`, gradients and strokes. Font attributes are part of the cascade: `<g font-size>` is inherited, a style sheet wins over them. | `paint/src/svg_text.rs`, `style/src/svg.rs` | ✅ |
| **E160-M4** | `opacity` of an SVG `<g>`, `<a>`, `<use>`, `<svg>`, `<image>` and `<text>`. It did nothing before. | `paint/src/display.rs` | ✅ |

## How it works

- **Missing images.** `boxtree::missing_images` goes over the tree right before it is laid out and turns
  such an `Image` box into an `inline-block` or a block with a text in it (`LayoutBox::missing`);
  `style_of` leaves out the sizes that do not count on a line. `ImageSource::missing` tells an image that
  is not there from one that scripts still wait for, which takes no room.
- **SVG text.** `svg_text::runs` gives each character what the lists say of it, cuts the text where one is
  moved or the element changes, and shifts each line by its anchor. The same runs are painted and
  measured. Text in one colour is drawn as text, a gradient or a stroke as the outlines of the letters.

## Numbers

- 1,704 of the 1,908 elements of `docs/examples` are where they are in Chrome and as large (1,693 before);
  1,839 are as large (1,829 before).
- Of 194 forms of missing images, the ones that differ are in "Not done".
- The WPT lists: `docs/WPT.md`.

## Not done

- `display: inline-block` on a missing image is taken as `inline`: its width does not count.
- SVG text: `text-decoration`, left-to-right words in right-to-left text, `writing-mode`,
  `lengthAdjust="spacingAndGlyphs"`, `::first-letter` and the `stroke` of `::selection`; text next to a
  `<textPath>` is not shown; the box of turned letters is that of straight ones.
- `ruby` columns: Chrome lets an annotation stand out of the line, and the box of a `<ruby>` is that of
  its base.
- The boxes of the options of a listbox, the grip of a `textarea`.
