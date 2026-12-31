# Roadmap — Epic 216: lines and marks of text

Emphasis marks, ruby annotations at their text, and what is new in the lines that decorate text
(CSS Text Decoration 4, CSS Ruby 1 §3.4).

| Milestone | What | Where | ✅ |
|---|---|---|---|
| **E216-M1** | Emphasis marks are characters of half the size, on the side `text-emphasis-position` tells, also in vertical text; a line has room for them. An annotation of a ruby is at the text of its base, in the half of the leading there (`ruby-position: under` too), and the marks of that text are outside it. | `layout/src/ruby.rs`; `emit_emphasis_marks` in `paint/src/display.rs` | ✅ |
| **E216-M2** | The values of these properties: which are valid, and how specified and computed ones are written (`from-font`, percentages, `blink`, two words). `currentcolor` is inherited as that. | `style/src/text_lines.rs` | ✅ |
| **E216-M3** | `text-decoration-inset` in each block that a box decorates, `box-decoration-break: clone` for each line; `text-decoration-skip-spaces`; `skip-ink: all`, and ink in vertical text; the thickness and the place `from-font`; an overline changes sides with an underline at the right; `display: contents` has no lines. | `layout/src/deco.rs`, `paint/src/decoration.rs` | ✅ |

WPT: 29,284 of 30,898 → 29,481 of 31,090. 192 tests are switched on (167 reftests, 25 testharness.js files), five that failed pass, and none is lost.

## Not done

- `text-decoration-skip-spaces` is `none` at first, not `start end`: browsers draw a line under kept spaces, and the references
  of the inset tests count on that.
- The lines, the shadow and the thickness that `::selection` sets.
- Emphasis marks in a `<textarea>`; the shadow of marks and lines in vertical text.
- Upright letters in a vertical line take their width, not the font size, so marks beside such an annotation are a pixel off.
- `-webkit-text-fill-color` and `-webkit-text-stroke`.
- Text in SVG has no lines of `display: contents` parts to leave out, and its shadow has neither its stroke nor its dashes.
- The rest of CSS Ruby: a ruby is still an inline block of rows, so the underline of a box around it does not go under it (`display: ruby` and its parts, `ruby-align`,
  `ruby-overhang`, breaks between its bases).
