# Roadmap — Epic 215: images in CSS

What a box shows of a picture (`object-fit`, `object-position`, `object-view-box`), and the values that are an image
(CSS Images 3 and 4).

| Milestone | What | Where | ✅ |
|---|---|---|---|
| **E215-M1** | One place fits what is replaced into its box: images, SVG images, posters, canvases. All of the picture is drawn at its place and cut at the box. | `fitted`, `emit_picture` in `paint/src/display.rs` | ✅ |
| **E215-M2** | `object-view-box`: the part of a picture that counts as all of it, also for its natural size. | `view_box` in `layout/src/inline.rs` | ✅ |
| **E215-M3** | `<embed>` and `<object>` show images, if `object-src` allows it, and fire `load` or `error`. | `embedded_image` in `layout/src/responsive.rs`; `js/src/dom/resource.rs` | ✅ |
| **E215-M4** | `contain-intrinsic-size` and its longhands, also the logical ones: the size of what is size-contained, in blocks, flex items, grids, replaced boxes and vertical lines. | `size_contained` in `style/src/computed.rs` | ✅ |
| **E215-M5** | `image(<color>)`; `cross-fade()` of any number of images and colors, added up (`plus-lighter`, which `mix-blend-mode` has now too); in an SVG image the background of its root, and `mix-blend-mode` and `isolation` of its parts. | `cross_fade_parse`; `paint/src/background.rs` | ✅ |
| **E215-M6** | `image-set()` with strings, `type()` and resolutions, which set the natural size, as those of a `srcset` do now; `content: url()` on elements; an image as an inside list marker has its place in the line. | `image_set_pick`, `DENSITY` in `style`; `at_density` in `layout` | ✅ |
| **E215-M7** | Image functions as text: which are valid, and how specified and computed values are written. Gradients and `color-mix()` in `hwb`. | `style/src/images.rs` | ✅ |
| **E215-M8** | `object-fit: cover scale-down`; invalid values of `object-position`, `image-rendering` and `image-orientation` are dropped; `currentcolor` in a rule is the color of the element also where a later rule sets that; a relative color in a gradient. | `style/src/{grammar,cascade}.rs` | ✅ |

WPT: 28,929 of 30,548 → 29,284 of 30,898. 350 tests are on that were off (298 reftests, 52 testharness.js files), six that failed
pass, and `grid-lanes-contain-intrinsic-size-row-004` fails: it passed because the `contain-intrinsic-inline-size` of its
reference was ignored, and the width of contained lanes counts no gaps here.

## Not done

- `image-resolution`: no browser has it.
- `cross-fade()`, gradients and `image()` in `content` and `list-style-image`, which take a `url()` or an `image-set()` of them.
- `contain-intrinsic-size: auto` does not remember the size a box had.
- `currentcolor` before a later `color` where the element has an `all` as well.
- `lh`, `sibling-index()` and `infinity` in gradients; stops of a `conic-gradient()` at the sum of an angle and a percentage;
  `display-p3-linear`; `none` in the colors of a gradient.
- A color keeps 8 bits for each part, so `color()` in a computed gradient is told as `rgb()`.
- Scripts know nothing of the size of an image that `content` shows, as they load only those of elements.
- The type of an `<object>` or `<embed>` without `type` whose URL has no extension of an image: it stays a box with its URL.
- The orientation in a PNG, and `image-orientation: none` on images of other origins.
- `contentDocument` of an `<object>` with an SVG image.
