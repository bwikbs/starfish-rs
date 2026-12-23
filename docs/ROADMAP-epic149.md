# Roadmap — Epic 149: fonts, images, colours, OffscreenCanvas

Runs beside Epics 145 to 148. `font-variant: small-caps` drew small letters
when the font had no small capitals. A variable font was measured at its
coordinates and drawn at the default ones, and `@font-face` knew a weight and a
style only. A colour was 8 bits of sRGB wherever it was, so a hue arc through
`color-mix()` lost what lies outside. `radial-gradient(red 40%, blue 40%)` was
red all over.

## Where it stands

Of the 70 failing reftests and 47 failing testharness files in the area,
47 reftests and 27 testharness files pass now.

| Cause | Tests | Count |
|---|---|---|
| no small capitals where the font has none (M1) | `CSS2/fonts/font-variant-applies-to-*` | 12 |
| what a font is asked for: axes, width, slant, descriptors of `@font-face` (M2) | `font-face-stretch-*-variable`, `font-face-style-*-variable`, `font-variation-settings-descriptor-03`, `-04`, `font-slant-2c`, `font-face-unicode-range-2` | 8 |
| no colour outside of sRGB (M3) | `gradient-longer-hue-*`, `gradient-increasing-hue-lch`, `gradient-decreasing-hue-lch` | 10 |
| ends of a gradient, images out of their box, values written wrong (M4) | `multiple-position-color-stop-radial`, `normalization-conic-degenerate`, `tiled-radial-gradients`, `object-position-png-*`, `image-set-negative-*`, four `parsing/*` | 11 |
| `light-dark()` was light; `currentColor` in `color` counted twice (M5) | `light-dark-*`, `color-mix-currentcolor-nested-for-color-property` | 3 |
| no `OffscreenCanvas`; a source partly outside of its image (M6) | `html/canvas/offscreen/*`, `createImageBitmap-*`, `2d.drawImage.broken`, `drawimage_html_image` | 30 |

## Design

- **M1** (`paint/src/font.rs`): `shape_small_caps` shapes the capitals of the
  small letters at 0.7 of the size, as Chrome. `ShapedGlyph::scale` says how
  large a glyph is drawn, `ShapedGlyph::query` gives the font at that size.
  Only `font-variant-caps` does it, not `font-feature-settings: "smcp"`: the
  style sends the feature `SMALL_CAPS`, whose tag no page can write.
- **M2**: `font-stretch`, `font-size-adjust`, the angle of `oblique`,
  `font-optical-sizing: none` and `font-synthesis` travel as entries of
  `font_variation_settings` with tags that begin with a zero
  (`FONT_STRETCH` …), so they reach every place text is measured or drawn, are
  part of the shape cache's key, and cost nothing where no page sets them.
  `FontDb::axes` makes the coordinates: weight, width, optical size and slant,
  within the ranges of `@font-face`; then its `font-variation-settings`; then
  those of the element. The glyph and outline caches have the coordinates in
  their key. `size-adjust` is a glyph scale, too. A face with a `unicode-range`
  is registered under a name of its own; `families_for` puts it before its
  family for the characters it is for. `@font-face` wins over an installed
  font of the same name.
- **M3** (`css/src/color.rs`): `WideColor` holds the channels of sRGB beyond
  their ends. `color-mix()` and `ColorMix` work on it; what the style keeps is
  the 8-bit colour, as before. Only a gradient stop has the wide one, and only
  when it is outside of sRGB (`GradientStop::wide`). The shader mixes and clamps
  its stops as they are, and looks at each of them for each pixel, so `bend`
  makes as many as the way between two colours takes, and no more. A grey takes the hue of the other colour. Stops with modern colours are mixed
  in Oklab by default. `substitute_text` replaces `var()` in the text of a
  function, so a colour next to it is not rounded on the way.
- **M4**: of two stops at the end of a radial gradient the second one goes on.
  An image that `object-position` moves out of its box is clipped; a poster
  follows `object-fit`. One stop makes a gradient. `positions_text` writes a
  position with the horizontal part first.
- **M5**: `light-dark()` stays a function until the style knows
  `ComputedStyle::dark`, which `color-scheme` sets; `normal` is what
  `<meta name=color-scheme>` says. In a dark scheme the system colours are
  Chrome's dark ones, also those of the UA sheet (links, text fields, buttons),
  the initial `color` of the root is white, and the canvas is `#121212`
  (`Page::canvas`). A frame has a canvas of its own when its scheme is not that
  of its `<iframe>`.
- **M6** (`dom/src/canvas.rs`, `js/src/dom/canvas.{rs,js}`): whoever reads or
  draws a canvas gets its pixels as they are then (`CanvasPixels`), and the ops
  it had become these pixels (`Document::canvas_settle`): each op is drawn once,
  and canvases drawn into each other cost what they draw. `state_ops` keeps the
  drawing state, with its clips and its `save()` stack. An `ImageBitmap` is a
  native object with such pixels and the flag whether scripts may read them;
  `close()` lets them go. An `OffscreenCanvas` has a canvas element behind it
  that is in no document. Text on a canvas that is read has the fonts of the
  page.

## Milestones

| # | What | Files | Check | Status |
|---|---|---|---|---|
| **E149-M1** | Small capitals. | `paint/src/{font,shape,raster,decoration}.rs`, `style/src/computed.rs` | `font-variant-applies-to-*`, `font-synthesis-small-caps*` | ✅ |
| **E149-M2** | Variable fonts, `font-stretch`, `font-size-adjust`, `font-synthesis`, the descriptors of `@font-face`. | `css/src/{model,parser}.rs`, `style/src/{properties,serialize}.rs`, `paint/src/font.rs` | `font-face-*`, `size-adjust*`, `font-size-adjust-*` | ✅ |
| **E149-M3** | Colours outside of sRGB in mixes and gradients. | `css/src/color.rs`, `style/src/gradient.rs`, `paint/src/gradient.rs` | `gradient-longer-hue-*` | ✅ |
| **E149-M4** | Ends of gradients, `object-position`, `image-set()`, canonical positions. | `paint/src/{gradient,display}.rs`, `style/src/grammar.rs` | `tiled-radial-gradients`, `parsing/*` | ✅ |
| **E149-M5** | `light-dark()` and `color-scheme`. | `style/src/{properties,cascade}.rs` | `light-dark-*` | ✅ |
| **E149-M6** | `OffscreenCanvas`, `ImageBitmap`, `createImageBitmap()`, `bitmaprenderer`; canvases as pixels. | `dom/src/canvas.rs`, `js/src/dom/canvas.{js,rs}` | `html/canvas/offscreen/*`, `tests/e102_security.rs` | ✅ |
| **E149-M7** | Integration. | docs | full lists | |

## Left

- **WOFF and WOFF2.** No web font in them loads; it needs an inflater and a
  Brotli decoder, which are not dependencies of `paint`. This is the largest gap
  for real pages. Tests: `first-available-font-002`, `font-language-override-01`
  (also needs the property), `font-size-adjust-text-orientation`,
  `slnt-variable`, `slnt-backslant-variable`. The nine
  `canvas.2d.fontStretch.*` pass because both sides fall back to the same font.
- **`currentColor` that is inherited.** A property keeps the colour, not the
  keyword, so `background-color: inherit` has the parent's:
  `color-mix-currentcolor-001`, `-002`, `nested-color-mix-with-currentcolor`,
  `color-stop-currentcolor`.
- **Computed colours are written as `rgb()`**: `color-mix-missing-components`,
  `color-mix-currentcolor-visited-getcomputedstyle`. The style would have to
  keep the space of each colour.
- `none` in a colour is 0 in a mix.
- No synthetic bold. `font-stretch`, `font-size-adjust` and the slant are not
  interpolated (Epic 139's part). `font-size-adjust` knows `ex-height` alone.
- In a dark scheme check boxes, radio buttons, sliders, gauges, the arrow of a
  `<select>` and scroll bars are still light ones, and `getComputedStyle()` says
  `color-scheme: normal`.
- `object-view-box`; the density of `image-set()` (`image-set-resolution-001`);
  `object-fit` of `<canvas>`, `<object>`, `<embed>` and of an SVG poster.
- `gradient-longer-hue-lch-001` and `-006` are 1 / 255 off in 120 and 40 pixels, 70
  and 20 are allowed: more stops cost each pixel of such a gradient;
  `gradient-to-transparent` 3 / 255 in 75; `image-orientation-mask-image` in 34,
  27 are allowed; `object-position-svg-*` 1 / 255.
- Canvas text: `direction`, `letterSpacing`, `wordSpacing`, `fontKerning`,
  `fontStretch` are kept and not drawn (`direction-rtl`).
- SVG images are not drawn on a canvas. Workers have no `OffscreenCanvas`, and
  none can be sent to one (`offscreencanvas.transferrable`).
- `variable-gpos-avar2`: `avar` version 2 is not in `ttf-parser`.
- `font-matching-rule-009` compares `serif` with the default font, which is a
  sans here.
- `system-color-hightlights-vs-getSelection-*`: a selection has a colour of its
  own, not `Highlight`.
