# Roadmap — Epic 148: 3D transforms, CSS transforms on SVG content

Runs beside Epics 145, 146 and 149. Each 3D function was flattened to a 2D
matrix when it was parsed (Epic 45), so `perspective` did nothing, a tree with
`preserve-3d` was a stack of flat pictures, and the back of a card was found by
the sign of a 2D determinant. And no style sheet moved an SVG shape: its
painter read the `transform` attribute alone.

## Where it stands

The failing reftests of the area at the baseline: 40, of which 27 pass now.

| Cause | Tests | Count |
|---|---|---|
| each box is a flat picture (M1, M2) | `transform3d-preserve3d-001`, `preserve3d-pseudo-element`, `composited-under-rotateY-180deg-preserve-3d`, `transform3d-perspective-origin-001`, `transform-interpolation-rotate`, `-rotate-slerp` | 6 |
| no `transform` of a style, no `transform-box` in SVG (M4) | `transform-box/*` (6), `transform-percent-010`, `zero-scale-svg-transform-inside-g-tag`, `inner-svg-css-transform` | 9 |
| an attribute with an error was half used (M4) | `svg-*-styles-014` (3), `svg-rotate-3args-invalid-*` (3) | 6 |
| a gradient in user space without `x2`; `<switch>` (M4) | `svg-gradientTransform-combination-001`, `use-switch` | 2 |
| a filter drawn small and enlarged; clips and full turns between pixels (M5) | `scale-transform-filtered-text`, `subpixel-perspective-translate-z-0`, `transform-input-016`, `-018` | 4 |

Outside of the list, reftests that failed at the baseline and are equal now:
`svg-transform-animation`, `contain-layout-017`, `contain-paint-021`,
`webkit-line-clamp-053`, `overflow-clip-transform-001`,
`overflow-auto-scrollbar-gutter-intrinsic-003` and six `position-sticky-*`.

## Design

- **M1** (`style/src/space.rs`): `TransformFn::Space` holds a function that
  leaves the plane; one that does not (`translate3d(1px, 2px, 0)`, `rotateZ()`)
  is the 2D one it was, so the common `translateZ(0)` costs nothing.
  `ComputedStyle::space` (boxed) has `perspective`, `perspective-origin`, the
  third value of `transform-origin` and `transform-box`. Two lists mix function
  by function (rotations about two axes as quaternions).
- **One place for the matrix** (`layout/src/space.rs`): `Map` is a transform,
  of the plane (six numbers, as before) or in space (4 × 4). `Place` is where a
  box is: a `space` map to the plane its 3D rendering context is seen on, and a
  `plane` map from there to the page. `Place::inside` flattens what is not
  `preserve-3d` and adds the `perspective`. The painter, the hit lists,
  `getBoundingClientRect`, `elementsFromPoint` and the scrollable overflow all
  go through these.
- **M2, order** (`paint/src/order.rs`, `scene.rs`): what is in one 3D rendering
  context is not painted nested but as a list of planes, each with its
  accumulated matrix. Of two planes that cover each other the one that is
  farther there goes first; else, and in one plane, the order of painting
  stands. A box that hides its back is asked by its accumulated matrix.
- **M2, pixels** (`paint/src/perspective.rs`): a plane whose picture is still
  affine (`rotateY()` without perspective, `translateZ()` with it) takes the old
  way. For another one, `PaintCmd::PushPerspective`: the group is drawn on a
  layer a whole number of times as large, as its nearest part needs, and each
  pixel takes the mean of what it covers there. So text is drawn at the size it
  is seen at.
- **M7, what it costs**: a layer is as large as what is drawn (text is measured,
  `raster::text_box`) and no larger than what is seen of it asks for; only its part
  with ink is taken over. A plane in a plane is drawn through both matrices and not
  on a layer in a layer (`shift::unnest`), unless a clip or an opacity is between
  them: those layers get smaller past the fourth. After 64M pixels a picture gets
  the rest of its planes roughly. The box of a `<g>` is measured once.
- **M7, past the eye**: `Map::seen` is what is painted, which can be without an end;
  `Map::rect`, for scripts and the scrollable overflow, divides each corner by its
  `w` whatever its sign, as Chrome does, so it has one.
- **M7, whose space** (`Place::within`, `in_inline`): a box is in the space of its
  parent, not of its containing block. The painter, the walk for hits and
  `elementsFromPoint` ask the same two functions.
- **M3** (`layout/src/rects.rs`, `js/src/dom/geometry.rs`): a rectangle goes
  once through the product of the matrices around it, not from box to box (two
  turns inside each other gave too large a box). `elementsFromPoint` orders
  what is in one space by how near it is at the point.
- **M4** (`paint/src/display.rs`, `svg_space`): the cascade first, then the
  attribute. The origin is 0 0 unless declared. Percentages are of the viewport,
  or of the box around the content; the box of a `<g>` is measured by painting
  it once, only when `transform-box` asks for it.
- **M5** (`paint/src/shift.rs`): a scale is baked into the lengths of filters,
  masks, basic shapes and text clips, so they are drawn as large as they are
  seen. Quarters of a turn have a sine and cosine without rounding errors, so
  they copy pixels.

## Milestones

| # | What | Files | Check | Status |
|---|---|---|---|---|
| **E148-M1** | The functions and properties of space; how they mix and are written. | `style/src/{space,computed,properties,serialize,interpolate}.rs`, `layout/src/space.rs` | `transform-interpolation-rotate*`, unit tests | ✅ |
| **E148-M2** | 3D rendering contexts, perspective, backs; will-change makes a stacking context. | `paint/src/{order,scene,perspective,raster,shift,display}.rs` | `transform3d-*`, `preserve3d-*`, `backface-*` | ✅ |
| **E148-M3** | Geometry for scripts, hit testing, scrollable overflow. | `layout/src/{rects,lib}.rs`, `js/src/dom/geometry.rs` | `e105_view` | ✅ |
| **E148-M4** | CSS transforms on SVG content; strict attributes; gradient percentages; `<switch>`. | `paint/src/{display,svg_path}.rs`, `js/src/dom/svg_dom.js` | `transform-box/*`, `svg-*-014` | ✅ |
| **E148-M5** | Effects under a scale; sharp clips on whole pixels. | `paint/src/{shift,display}.rs` | `scale-transform-filtered-text` | ✅ |
| **E148-M7** | Review: overflow past the eye, absolute boxes in space, bounded layers, `<g>` measured once, `getCTM` with percentages, unitless `-webkit-perspective`. | `layout/src/space.rs`, `paint/src/{perspective,shift,raster,display}.rs`, `js/src/dom/{geometry,svg}.rs`, `css/src/parser.rs` | unit tests that count layers and boxes, `e105_view` | ✅ |
| **E148-M8** | Review: a corner beside the eye, hits in what is cut away or on a hidden side. | `layout/src/space.rs`, `js/src/dom/geometry.rs`, `paint/src/order.rs` | unit test, `e105_view` | ✅ |
| **E148-M6** | Integration: every list against `tests/wpt/baseline/`; bench; HANDOFF. | docs | | |

## Left

- Two planes that go through each other are ordered where they overlap, not
  cut at the line they share. No test of the lists shows it.
- `transform-interpolation-perspective` and `backface-visibility-hidden-animated-001`
  passed because neither side had any depth; they need an animation that goes
  past its ends and one that has started. With Epic 139 merged in, both pass,
  and so does `rotate-animation-with-will-change-transform-001`.
- `translate`, `rotate` and `scale` with a third value are not mixed in it, and
  `perspective` is not animated: `animate.rs` belongs to Epic 139. Two lists with
  other functions are mixed matrix entry by matrix entry when one leaves the plane.
- A block in an inline element gets the `perspective` of the block around that when
  the scrollable overflow is measured (nowhere else).
- Hundreds of `preserve-3d` boxes with a `perspective` in each other, on a page
  that is 20000px high, take seconds: each plane covers most of the page.
- Hit lists hold rectangles: a tilted box is hit in the box around it
  (`elementsFromPoint` is exact).
- `filter: url()` under a scale (`filter-scale-001`, `filter-scaling-001`): the
  graph has a matrix of its own; an SVG mask and a clip path of path data are
  only moved, too.
- `transforms-skewX`, `-skewY`: the edge of a skewed box is a filtered pixel, not
  the exact coverage (54 levels off where 9 are allowed).
- `getBoundingClientRect` of an SVG shape is empty, whatever moves it. SMIL's `animateTransform` loses against a declared
  `transform`.
- `transform-origin-valid`: a declared `left` is written back as `left`, not as
  `left center`. `-webkit-perspective: calc(1000)` is taken.
- Not transforms: `transform-iframe-scroll-position` (a frame that scrolls itself),
  `marker-005` (text), `use-inheritance-nth-*` (a cascade for each instance),
  `chromium-paint-holding-timeout`, `offset-*-interpolation-001` and
  `transform-interpolation-skew` (Epic 139).
