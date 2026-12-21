# Roadmap — Epic 117: SVG DOM — animated attributes and the SMIL timeline

Runs after Epic 116. `svg_animations` is the largest failing testharness
list for one cause (1 / 273): every test drives the SMIL timeline from
script (`svg.pauseAnimations()`, `svg.setCurrentTime(t)`) and reads the
animated value through the SVG DOM (`rect.width.animVal.value`,
`text.x.animVal.getItem(0)`, `marker.orientAngle.animVal`,
`g.transform.animVal`), sometimes `getComputedStyle()` of an animated
property. The engine samples SMIL at the render clock (E100-M3,
`paint/src/smil.rs`) but has no SVG DOM: every SVG element but `<svg>` is
an `SVGElement` with no attribute interfaces, and nothing in script can
pause or seek the timeline.

## Where it stands

Measured at `683668339` (after Epic 116):

| List | Before |
|---|---|
| `svg_animations` testharness | 1 / 273 |
| `svg_types` testharness (6 in the list; 81 in `svg/types/scripted/`) | 0 / 6 |
| `svg_animations` reftest | 5 / 16 |

The failures of `svg_animations`: `pauseAnimations` is not a function
(187), `rootSVGElement` unset by an earlier script error (35), timeouts
(20, `beginElement` / events), not run (18, clock value parsing needs
`setCurrentTime`).

## Design

- **Interfaces (M1)**: each SVG element gets its SVG 2 interface
  (`SVGRectElement` < `SVGGeometryElement` < `SVGGraphicsElement` <
  `SVGElement`, `SVGAnimateElement` < `SVGAnimationElement`, the filter
  primitives, …) from one table in `interfaces.rs`.
- **The timeline (M1)**: the SMIL document time is the render clock until a
  script pauses or seeks it. `Document` keeps the changes (script clock →
  document time, paused or running) so a render at any `--at` maps its
  clock to document time as the window does; `smil::sample` reads that.
  `SVGSVGElement.pauseAnimations / unpauseAnimations / animationsPaused /
  getCurrentTime / setCurrentTime`.
- **Base values (M2)**: `SVGAnimatedLength` / `Number` / `Integer` /
  `Enumeration` / `Boolean` / `String` / `Rect` / `Angle` /
  `PreserveAspectRatio` / `LengthList` / `NumberList` / `TransformList`
  and their item types (`SVGLength`, `SVGNumber`, `SVGAngle`, `SVGRect`,
  `SVGTransform`, `SVGMatrix`); `baseVal` reflects the attribute (reading
  parses it, writing serialises it back), per element and attribute from a
  table.
- **Animated values (M3)**: `animVal` is the SMIL sample of that attribute
  at the document time (paint registers the sampler with the script side,
  as it does the sheet collector), read-only; `getComputedStyle()` sees
  SMIL-animated properties.
- **Animation elements (M4)**: `targetElement`, `getStartTime`,
  `getCurrentTime`, `getSimpleDuration`, `beginElement(At)` /
  `endElement(At)` (script instance times in the timing model),
  `beginEvent` / `endEvent` / `repeatEvent`.

## Milestones

| # | What | Files | Check | Status |
|---|---|---|---|---|
| **E117-M1** | Plan; SVG element interfaces (`interfaces.rs` `SVG_INTERFACES`); the document timeline from script (`Document::smil_time` / `set_smil_clock`, `svg.{rs,js}`), the render's SMIL sample at that time. | `js/src/dom/{interfaces,svg}.{rs,js}`, `dom/src/lib.rs`, `paint/src/lib.rs` | `svg_animations` 1 → 5 / 273, `svg` reftest 93 → 95 / 177, no loss; `cargo test --workspace` 3,065 | ✅ |
| **E117-M2** | The SVG DOM types (`SVGLength` / `Angle` / `Number` / `Rect` / `Point` / `Matrix` / `Transform` / `PreserveAspectRatio`, the four lists, the `SVGAnimated*`) and every element's animated attributes from one table (`reflect`); `baseVal` reads and writes the attribute, lists copy what they are given; units through `style::unit_px`. | `js/src/dom/svg.{rs,js}`, `style/src/lib.rs` | `svg/types/scripted/` 0 → 45 / 64 (the rest: `getBBox` / `getCTM` / `getTotalLength`, `lh` / `cap` in CSS sizes), `svg_animations` 5 → 27 / 273, no loss; `cargo test --workspace` 3,066 | ✅ |
| **E117-M3** | `animVal` from the SMIL sample (paint registers `set_smil_sampler`; an animation to a value the attribute cannot take has no effect); `getComputedStyle` styles the document as SMIL animates it and reports the SVG paint properties (`fill`, `stroke`, `stop-color`, …) paint reads from attributes and inline style; angles interpolate across units. Found: Boa did not let a function see a `let` / `const` a later script declares (fixed in `third_party/boa_engine`). | `js/src/dom/{svg,computed}.rs`, `paint/src/{lib,smil}.rs`, `boa_engine/src/environments/runtime/mod.rs` | `svg_animations` 27 → 128 / 273; all testharness lists no loss (the Boa fix: `selection` 15 → 44, `shadow_dom_basic` 14 → 28, `css_css-align` 3 → 21, …); `cargo test --workspace` 3,068 | ✅ |
| **E117-M4** | `SVGAnimationElement`: `targetElement`, `getStartTime` / `getCurrentTime` / `getSimpleDuration`, `beginElement(At)` / `endElement(At)` (instance times kept in `Document`); `beginEvent` / `endEvent` / `repeatEvent` (`TimeEvent`, `onbegin` / `onend` / `onrepeat`) sent when the timeline gets to them, once a page listens; event-based `begin` / `end` (`x.click`, `a.endEvent+1s`); a seek's begin / end. `getBBox`, `getCTM`, `getScreenCTM`, `getTotalLength`, `getPointAtLength`, `DOMPoint` (paint registers the geometry). Found: `.svg` documents went through the HTML parser (now XML, the `<svg>` a block replaced box of the initial containing block); an atomic inline's client rect was its margin box. | `js/src/dom/svg.{rs,js}`, `paint/src/{lib,smil}.rs`, `dom`, `layout/src/{boxtree,rects}.rs` | `svg_animations` 128 → 182 / 273, `svg/types/scripted/` 45 → 49 / 64; `cargo test --workspace` 3,071 | ✅ |
| **E117-M5** | Integration: the lists against `tests/wpt/baseline/`; example; bench; HANDOFF. | docs | no loss | ⬜ |
