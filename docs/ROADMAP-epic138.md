# Roadmap — Epic 138: painting effects

Runs after Epic 132, beside Epics 133 to 137. The effects a box is painted
with: `backdrop-filter`, `filter`, `clip-path`, `box-shadow`, `border-image`
and scrollbars. Each cause below is one place where an effect was dropped, ran
in the wrong order, or was computed in the wrong box.

## Where it stands

Of the 75 tests of these lists that fail in the baseline (`css/filter-effects`,
`css/css-masking/clip-path`, `css/css-backgrounds`, `css/css-transforms`,
`css/css-overflow`), by cause:

| Cause | Tests | Count |
|---|---|---|
| `will-change` and `backdrop-filter` make no Backdrop Root | `backdrop-filter-backdrop-root-*` | 6 |
| `url()` in `backdrop-filter` is dropped | `backdrop-filter-svg` | 1 |
| `clip-path: url()` on a box is dropped (it is in the references); margin box from the used margins; the clip runs before the filter | `clip-path-path-001`, `-002`, `clip-path-polygon-008`, `clip-path-inline-004`, `clip-path-filter-order` | 5 |
| No `shape()` | `clip-path-shape-003`, `-004` | 2 |
| Sharp shadows are drawn through a mask; none on an inline box | `box-shadow-039` to `-042`, `box-shadow-overlapping-001` | 5 |
| A filter does not see what is outside of the page | `filters-drop-shadow-003`, `drop-shadow-with-3d-transform` | 2 |
| Pieces of an SVG border image keep their proportions | `border-image-image-type-002`, `-004`, `-005` | 3 |
| `scrollbar-gutter` keeps space for bars that take none | `scrollbar-gutter-002`, `-003`, `-rtl-002` | 3 |

The counts are pixel comparisons of the test and its first reference, not runs
of `starfish wpt`.

## Design

- **M1** (`style/src/properties.rs`, `paint/src/display.rs`): a new flag,
  `will_change_root`: `will-change` names a property that makes a Backdrop Root
  (Filter Effects 2 §3). It and a non-empty `backdrop-filter` ask for a layer
  (`needs_layer`), and so make a stacking context.
- **M2** (`display.rs`, `raster.rs`): `filter_layers` (from
  `push_layer_effect`) makes one layer for each function; the backdrop command
  keeps them in `graph` and applies them to its copy of the pixels, the first
  function first. The backdrop counts as tainted: a frame may be in it.
- **M3** (`display.rs`): `ClipShape::Url` becomes a `PushSvgClip`; its shapes
  now have a `clip-rule`. The user space starts at the border box's corner, or
  is the bounding box (`clipPathUnits`). With clips and a filter there are two
  layers: opacity, blending and mask, then the clips, then the filter.
- **M4** (`properties.rs`, `display.rs`): `ClipShape::Shape` keeps the commands;
  `shape_path_data` turns them into path data for a box of a given size.
- **M5** (`raster.rs`, `layout/src/inline.rs`): `fill_around` fills four
  rectangles around the box or the hole, each as a background.
- **M6** (`raster.rs`): `beyond_canvas` takes the reach of the filter;
  `draw_beyond` draws the group on a layer as large as needed.
- **M7** (`border_image.rs`): the whole image is drawn at its natural size under
  a matrix which stretches it.
- **M8** (`layout/src/block.rs`): the code that kept 12px is gone. Scrollbars are
  overlays here, for which the property has no effect (CSS Overflow 3 §3.3).
- **M9** (`display.rs`, `raster.rs`): the backdrop command has the clips of its
  box and a round one for its corners.

- **M10** (`style/src/interpolate.rs`, `raster.rs`): `ClipShape::Mix` keeps both
  shapes; their paths are mixed point by point. Transitions do not use it yet.

## Milestones

| # | What | Files | Check | Status |
|---|---|---|---|---|
| **E138-M1** | Backdrop Roots. | `properties.rs`, `computed.rs`, `display.rs` | `backdrop-filter-backdrop-root-*` | ✅ |
| **E138-M2** | `url()` in `backdrop-filter`. | `display.rs`, `raster.rs`, `shift.rs` | `backdrop-filter-svg` | ✅ |
| **E138-M3** | `clip-path: url()` on a box; its margin box; the clip after the filter. | `display.rs`, `raster.rs`, `properties.rs` | `clip-path-path-*`, `clip-path-polygon-008` | ✅ |
| **E138-M4** | `shape()` in `clip-path`. | `properties.rs`, `computed.rs`, `display.rs` | `clip-path-shape-*` | ✅ |
| **E138-M5** | Sharp shadows; shadows of inline boxes. | `raster.rs`, `inline.rs` | `box-shadow-039` to `-042` | ✅ |
| **E138-M6** | Filters reach outside of the page. | `raster.rs` | `filters-drop-shadow-003` | ✅ |
| **E138-M7** | SVG border images. | `border_image.rs`, `display.rs` | `border-image-image-type-*` | ✅ |
| **E138-M8** | `scrollbar-gutter` with overlay scrollbars. | `block.rs` | `scrollbar-gutter-*` | ✅ |
| **E138-M9** | Backdrop filters cut by corners and clips. | `display.rs`, `raster.rs` | `backdrop-filter-plus-mask` (not in the lists) | ✅ |
| **E138-M10** | `clip-path` in keyframes: two shapes of one kind, or `path()` and `shape()`, are mixed. | `interpolate.rs`, `raster.rs` | `clip-path-*-interpolation-*` | ✅ |
| **E138-M11** | Integration: every list against `tests/wpt/baseline/`; bench; HANDOFF. | docs | `docs/WPT.md`, Epic 133–138 | ✅ |

## Left

- `overflow-clip-margin` (4 tests: `-002`, `-011`, `-mul-column-*`): the property
  is not read at all; it needs the clip and the scrollable overflow.
- 3D (`composited-under-rotateY-180deg-preserve-3d`, `preserve3d-pseudo-element`,
  `transform3d-preserve3d-001`): `preserve-3d` has to multiply 4×4 matrices down
  the tree; each box is flattened to a 2D matrix now.
- Filters under a scale (`filter-scale-001`, `filter-scaling-001`,
  `scale-transform-filtered-text`): the layer is drawn at 1x and then scaled.
- `background-position` with `min()` / `max()` of percentages (2 tests):
  `LengthPct` has no such form, and the two are compared after layout.
- `background-size: -1px`, `box-shadow: inherit` of `currentcolor` (the color is
  resolved in the parent), `border-radius` of an inline box on two lines
  (`border-radius-012`), and `box-shadow-multiple-001` (one off in a color).
- `backdrop-filter-reference-filter`: the filter runs in `linearRGB`, the default,
  and the reference is an sRGB `invert()`.
- `filter-invalid`, `backdrop-filter-invalid`: a `<rect>` sized by a stylesheet
  rule (SVG content, Epic 137).
- `<clipPath>` with `<text>`, `<use>` or a `clip-path` of its own.
- An animation of `opacity` that is in effect makes no Backdrop Root; only
  `will-change` does.

## Results (M11)

- `docs/WPT.md`, Epic 133–138: `css_filter-effects`, `css_css-masking`,
  `css_css-backgrounds`, `css_css-overflow` reftests; no loss.
- With M10, `clip-path` animations that a script cancels or seeks (not in the
  lists) show their first frame: the clock of the page does not follow the
  script when it is rendered. They were right before by ignoring keyframes.
