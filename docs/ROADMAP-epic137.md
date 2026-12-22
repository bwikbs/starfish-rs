# Roadmap — Epic 137: SVG properties, text on paths, markers, context paint

Runs after Epic 132, beside Epics 133 to 138. The SVG painter took `fill`,
`cx`, `marker-end` and the like from the attributes and the text of
`style=""`, so no style sheet reached an SVG shape. A `<textPath>` followed
only the `d` of a `<path>`; a marker was an unscaled copy on the first or
last point; `context-fill` and `context-stroke` were unknown.

## Where it stands

The failing reftests of `svg/geometry`, `svg/text`, `svg/painting/reftests`
and `svg/styling` at the baseline: 49. Compared with the E132-M2 binary, 40
are equal now, 4 more are within their `fuzzy` range (marked *), 5 are left.

| Cause | Tests | Count |
|---|---|---|
| no SVG property from a sheet, no `var()` in an attribute, bad radii (M1) | `circle-*`, `ellipse-*`, `rect-*` (`circle-002`*, `ellipse-002`*), `css-var-on-length-attributes-01`, `-03`, `-06`, `rect-sizing-viewport-units`, `use-element-*-selector`, `transform-dynamic-change` | 23 |
| what a `<textPath>` runs along (M2) | `multiple-textpaths`, `text-path-transformed`, `textpath-path-attr*`, `textpath-pathlength-css-display-none`, `textpath-shape-001`, `textpath-side-001`*, `-003`, `-005`* | 10 |
| where a marker is, how large, which way (M3) | `marker-path-*` | 8 |
| no context paint (M4) | `paint-context-004`, `-008`, `text-context-fill` | 3 |

Outside of these lists, 50 more reftests of `svg/` and 9 of `css/` that have
SVG in them became equal.

## Design

- **M1** (`style/src/svg.rs`): `ComputedStyle::svg_property` holds the SVG
  properties an element *declares*, checked, with `var()` and lengths
  resolved: a `Length` for `x`, `y`, `cx`, `cy`, `r`, `rx`, `ry`, the text for
  the others. They are not inherited there: the painter hands them down
  itself, since the content of a `<use>` inherits from the `<use>`. It asks
  `svg_prop` / `attr_opt_f` (`paint/src/display.rs`): the cascade first, then
  the presentation attribute. `width` and `height` are properties of `<rect>`
  and `<image>`, not of an inner `<svg>`. A presentation attribute with a
  `var()` is a hint (`style/src/hints.rs`). An SVG file used as an image gets
  the styles of its own `<style>` (`ParsedSvg::styled`); before, the painter
  looked its nodes up in the styles of the page.
- **M2**: `textpath_line` gives the points a `<textPath>` runs along: its
  `path`, else the shape it refers to (`geom_ops`: any shape as a path, from
  the point SVG 2 names), with the `transform` of the shape. `side="right"`
  turns the line round. `path_length` (attribute or `path-length`) scales
  `startOffset` and the dashes. `raster.rs`: a dashed shape and a stroked
  circle are drawn from `geom_ops`; `map_px` grows a box before it rounds it,
  for a line along whole pixels had no area and vanished in a clip.
- **M3**: `marker_vertices` walks the segments (`svg_path::parse_segments`: an
  arc is one, though several curves) and gives each vertex the direction
  halfway between those of its segments. `paint_one_marker` sets up the
  marker's viewport.
- **M4**: `SvgCtx::context` holds the two paints of the nearest `<use>` or
  marked shape, with the box and the user space a paint server lies in. The
  box of a `<use>` is measured by painting its content once more, only when
  one of the paints is a `url()`. `SvgCtx::open` cuts a `<use>` or marker
  inside its own content.
- **M5**: `fill-opacity`, `fill-rule`, `text-anchor` are inherited; the
  attributes `color` and `display` reach the cascade.

## Milestones

| # | What | Files | Check | Status |
|---|---|---|---|---|
| **E137-M1** | SVG properties from the cascade; `d`; `display: none`; sheets in SVG images. | `style/src/{svg,cascade,computed,hints,properties}.rs`, `paint/src/{display,image_store,svg_path,svg_viewport}.rs` | `svg/geometry/reftests`, `css-var-on-*`, `use-element-*` | ✅ |
| **E137-M2** | The line of a `<textPath>`; `pathLength`. | `paint/src/{display,raster,smil}.rs` | `textpath-*`, `svg/path/distance` | ✅ |
| **E137-M3** | Markers of SVG 2; `paint-order: markers`. | `paint/src/{display,svg_path}.rs` | `marker*` | ✅ |
| **E137-M4** | `context-fill`, `context-stroke`. | `paint/src/display.rs` | `paint-context-*` | ✅ |
| **E137-M5** | Inherited `fill-opacity`, `fill-rule`, `text-anchor`; `color`, `display` attributes. | `paint/src/display.rs`, `style/src/{svg,hints}.rs` | `use-symbol-display-none`, `currentColor-override-*` | ✅ |
| **E137-M6** | Integration: every list against `tests/wpt/baseline/`; bench; HANDOFF. | docs | `docs/WPT.md`, Epic 133–138 | ✅ |

## Left

- The CSS properties `transform`, `translate`, `transform-origin`,
  `transform-box` on SVG elements, which the painter does not read:
  `zero-scale-svg-transform-inside-g-tag`, `text-path-transformed-002`,
  `svg/styling/render/transform*`, `paint-context-007`. Transforms were
  Epic 138's.
- A `<use>` shows the styles of the element it copies. Selectors that match
  only outside of the instance, and transitions or animations of its own, need
  a cascade for each instance: `use-element-animations`, `use-inheritance-001`.
- `css-var-on-length-attributes-quirk`: a number a `var()` gives is a length in
  quirks mode; the cascade does not know the mode where it applies values.
- `text-font-face-load-image`: `@font-face` in an SVG image.
- Two tests that were equal because neither side drew anything still need a
  feature: `svg/path/bearing/zero` (the `B` command) and
  `svg/shapes/reftests/pathlength-004b` (`<script href>` in SVG).
- SVG properties are not animated by `@keyframes` or transitions in between,
  and `getComputedStyle` does not see those of a sheet.
- `clip-path`, `mask` and `filter` on an SVG element still come from the
  attribute or `style=""` alone.

## Results (M6)

- `docs/WPT.md`, Epic 133–138: `svg` reftests 95 → 150 / 177. Lost:
  `pathlength-004b`, `marker-005` (see there).
- About 3 µs more a shape (`docs/BENCH.md`).

## Found and fixed during the integration

- A path with a fill and no area (a line without a stroke) was painted.
- The UA sheet's `[hidden]` took SVG elements away, too; it is for HTML ones.
- An animation of `display` from the value underneath began as `none`.
