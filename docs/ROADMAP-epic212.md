# Roadmap — Epic 212: shapes

| Milestone | What | Where | ✅ |
|---|---|---|---|
| **E212-M1** | Lines go by the outline of a float with `shape-outside`: circles, ellipses, insets with round corners, polygons, `path()` and `shape()`, or the round corners of the margin, border, padding or content box alone. Blocks and other floats still go by its margin box. | `Outline` in `layout/src/shape.rs`; `line_offsets` in `float.rs` | ✅ |
| **E212-M2** | `shape-margin`, with round corners, cut to the margin box. | `Outline::of` | ✅ |
| **E212-M3** | `shape-outside: <image>` and `shape-image-threshold`: URLs and gradients. An image of another origin counts only if CORS lets the page read it. | `filled_rows` in `paint/src/image_store.rs`, `shape_image` in `responsive.rs` | ✅ |
| **E212-M4** | A `<body>` whose `overflow` is the window's lets its margins meet those of its content. | `lay_out` | ✅ |
| **E212-M5** | `clip-path` on SVG elements takes basic shapes, `fill-box`, `stroke-box` and `view-box`, from the attribute, a rule or `style`. What is in a `<clipPath>` can be clipped, as can the `<clipPath>`; `<text>` and `<use>` count in it, hidden elements and containers do not. An empty `<clipPath>` hides what refers to it. | `paint/src/svg_clip.rs` | ✅ |
| **E212-M6** | An SVG document fills the window, and `clip-path`, `opacity` and the like work on its root. The `clip-path` of the document element clips the background of the canvas. `maskContentUnits`. Percentages in a `<clipPath>` of an HTML element are of the window. | `replaced_size`, `owns_effects`, `build_display_list` | ✅ |
| **E212-M7** | A circle or an ellipse on its way to another is one itself, also from a radius of 0, and in SVG. | `mix_shapes` in `style/src/interpolate.rs` | ✅ |

WPT: 27,647 of 29,293 → 27,983 of 29,615. 322 tests are on that were switched off, 4 that failed pass, one that passed by
accident fails (see below).

## Not done

- The layout a script asks for between two frames (`offsetTop`) knows no pixels: a shape of an image is the margin box there.
- An image over 4096 pixels on a side makes no shape. The parts of one `path()` are joined.
- `clip-path` on an inline box of several lines clips each line by its own box.
- `polygon(round …)`, `<clipPath>` in another file.
- `<foreignObject>` is not drawn, so it is not clipped either.
- Of `<mask>`: `x`, `y`, `width`, `height`, `maskUnits`, `mask-type`, and an empty one hides nothing.
- An `<image>` of SVG has no `load` event. `svg/painting/mask-containing-image-with-clip-path`, which waits for one to size
  its `<clipPath>`, passed only because an empty one clipped nothing.
- One element goes through 200 `<clipPath>`s, one in another, at most (`CLIPS`); the others clip nothing.
- What the pointer finds: text in a `<clipPath>` lets nothing through, and shapes that are clipped themselves count whole.
