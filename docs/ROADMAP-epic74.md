# Roadmap — Epic 74: SVG stroke round 2 (dashes, miter limit, paint-order)

SVG shapes stroke today with only width/cap/join (E9-M2), and only `fill`/`stroke`/
`stroke-width` cascade from a `<g>` (`SvgCtx`). `stroke-dasharray` — one of the
most common SVG attributes (dashed guides, chart grids, "draw-on" icons) — is
ignored entirely, so dashed strokes render solid. This epic fills in the rest of
the SVG stroke model on the existing `SvgShape` → `draw_svg_shape` path, using
tiny-skia's native `StrokeDash`/`miter_limit`.

Same per-milestone pipeline. Additive: a shape with none of the new properties
renders byte-identically (golden + existing SVG tests unchanged).

| Milestone | Scope | Crates | Done-when | Status |
|-----------|-------|--------|-----------|--------|
| **E74-M1** | **`stroke-dasharray` + `stroke-dashoffset`**: parse a comma/space separated list of non-negative user-unit lengths (odd count → list repeated to even, per spec; `none`, any negative, or an all-zero sum → solid); `stroke-dashoffset` shifts the pattern start. Carried on `SvgShape` as a new `stroke_style: SvgStrokeStyle` and applied via `tiny_skia::StrokeDash`. | `paint` | `stroke-dasharray="10 5"` paints alternating dash/gap along a line; dashoffset shifts it; invalid lists stay solid (tested + visual) | ☐ |
| **E74-M2** | **`stroke-miterlimit` + stroke-property inheritance**: `stroke-miterlimit` (≥1, default 4) feeds `Stroke::miter_limit`; `stroke-linecap`/`-linejoin`/`-miterlimit`/`-dasharray`/`-dashoffset`/`stroke-opacity` now cascade from an ancestor `<g>` like `fill`/`stroke` already do (inline style > attribute > inherited > initial). | `paint` | a sharp miter join bevels under `stroke-miterlimit=1` and spikes under the default; `<g stroke-dasharray="4">` dashes its children (tested + visual) | ☐ |
| **E74-M3** | **`paint-order` + `vector-effect: non-scaling-stroke`**: `paint-order: stroke` (or `stroke fill`/`stroke markers …`) strokes before filling, so the fill covers the inner half of the stroke; `vector-effect: non-scaling-stroke` keeps the stroke width (and dash lengths) in canvas px regardless of the viewBox/`transform` scale, by stroking the device-space path. | `paint` | a thick stroke under `paint-order=stroke` shows only its outer half; a 2px non-scaling stroke in a 10× viewBox stays 2px wide (tested + visual) | ☐ |

## Non-goals (deferred)

- Percentage dash lengths (`%` of the viewport diagonal) and `em`/other units —
  only unitless/`px` user lengths.
- `paint-order` affecting `<text>` glyph runs (shapes only) and marker ordering
  (`markers` keyword is accepted but markers keep painting last).
- `stroke-linejoin: miter-clip`/`arcs` (SVG 2) — map to `miter`.
- Canvas 2D `setLineDash` (separate API surface, untouched).
