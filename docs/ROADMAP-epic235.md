# Epic 235: what was left of the 2D canvas

`html/canvas` of WPT: 2,437 of its testharness tests were in none of our lists, and 1,174 of them passed. 171 tests of the lists were switched off.

## How

| | |
|---|---|
| M1 | An `OffscreenCanvas` is transferred: the message holds its size and a port, and what is drawn in a task is sent as a bitmap to the element of `transferControlToOffscreen()` in the next one (`touch` in `canvas.js`). Workers have the canvas classes, `createImageBitmap()` and the `DOMPoint` ones. |
| M2 | The context: `beginLayer()` and `endLayer()` (ops `BeginLayer`, `EndLayer`; a layer that is open is not shown, and the canvas cannot be read then), `createConicGradient()`, `alpha: false`, gradients and patterns that change after they are set, `ImageData` of `rgba-float16`, `drawFocusIfNeeded()`, `bitmaprenderer` off the page. What is in a canvas can have the focus. An SVG image is drawn when the script does it, not when the page is painted; an image that is not there yet draws nothing. |
| M3 | Text: `letterSpacing`, `wordSpacing`, `fontKerning`, `fontVariantCaps`, `direction`, `lang`, `textRendering`, the baselines of the font, and the ink of `measureText()`. `ctx.font` is parsed as CSS (`style/src/canvas.rs`) and given back as CSS has it. The font is recorded with the text that is drawn. |
| M4 | Beyond the canvas: `blur()` and `drop-shadow()` take a standard deviation, but it was halved as if it was the blur radius of a shadow. `hue`, `saturation`, `color` and `luminosity` clip a colour that is out of the gamut (tiny-skia leaves those that get too dark). `getComputedStyle()` tells the used `width` of an inline canvas or image. `length` of a typed array makes no string. |

WPT: 32,270 of 33,849 → 34,767 of 36,336. The passing tests that are not tentative are in `testharness/html_canvas.res`, a new list.

## Not done

- Colour spaces: a canvas holds 8-bit sRGB, and `getContextAttributes()` says so; `display-p3`, the linear ones and `float16` are not there.
- `filter` of `beginLayer()`: of the objects only `gaussianBlur` and `dropShadow`; the others change nothing.
- A layer is as large as the bitmap: a filter of it does not see what is outside. A shadow from more than 1,024 pixels away is not seen.
- An SVG image has the pixels of its own size, also where it is drawn larger or resized by `createImageBitmap()`.
- `lang` and `textRendering` do not change the shapes of the text, nor do variation selectors.
- A video is no source. `CSSRGB` and the like are no colours.
- What a transferred canvas drew of another origin does not get to the element.
- A filter with a colour of `:visited` does not taint the canvas: that selector never matches here, so nothing is told by it.
- The grids of blend modes with a filter differ from the reference pictures by 2 levels in more pixels than they allow.
- `css-paint-api/paint2d-conicGradient.https.html` fails now: it passed because neither picture had a gradient. There are no paint worklets.
