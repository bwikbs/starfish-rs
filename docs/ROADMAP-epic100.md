# Roadmap — Epic 100: graphics — SVG filters, SMIL, Web Animations, Canvas

Tracking issue #2, epic issue #6. Runs after Epic 102 (order in
`docs/WPT.md`). Goal: SVG filters beyond `feGaussianBlur`, declarative
(SMIL) and scripted (Web Animations) animation, and the Canvas 2D API
pieces real pages use.

Baseline (`tests/wpt/baseline/`; testharness from E102-M6, reftest /
crashtest from E98-M6):

| List | Tests | Subtests |
|------|-------|----------|
| th `2dcontext` | 36 / 634 | 61 / 815 |
| th `css_css-animations` | 8 / 19 | 33 / 63 |
| th `css_css-transitions` | 4 / 21 | 12 / 86 |
| th `web-animations` | 1 / 1 | 3 / 3 |
| th `css_filter-effects` | 0 / 1 | 0 / 1 |
| ref `css_filter-effects` | 81 / 131 | – |
| ref `svg` | 75 / 177 | – |
| ref `css_css-animations`, `css_css-transitions`, `web-animations` | 2 / 6, 2 / 3, 1 / 1 | – |
| crash `css_filter-effects`, `svg`, `web-animations` | 18 / 18, 38 / 38, 16 / 16 | – |

The C++ lists have one `web-animations` testharness test and no SMIL list;
E100-M4 adds `tests/wpt/lists/testharness/web-animations_api.res` and
E100-M3 adds `tests/wpt/lists/reftest/svg_animations.res` (or a
testharness list, whichever the pinned `svg/animations/` tests are) —
pinned-WPT paths, a `# source: E100-Mk` first line.

## C++ reference (bwikbs/starfish `bfb7295`, read only — no code is copied)

`src/core/dom/svg/SVGFE*`, `src/core/animation/` (`Animation.idl`,
`SVGAnimationApplier.cpp`), the canvas sources under `src/core/`;
`docs/Spec.md` "SVG > Filter primitives", "SMIL animation", "Web
Animations", "Canvas". Read with
`git -C ~/workspace/work_lwe/work1/starfish show bfb7295:<path>`.

## Interfaces (landed in M1)

- `starfish_style::AnimationOverrides { effects: HashMap<NodeId,
  Vec<OverrideEffect>> }`, `OverrideEffect { keyframes: Vec<(f32,
  Vec<(String, String)>)>, progress: f32 }` and
  `starfish_style::apply_overrides(doc, tree, overrides, vp)`: animation
  effects that don't come from the cascade. Their owner resolves timing
  (delay, iterations, direction, easing, play state, the clock) to an eased
  `progress`; `apply_overrides` interpolates the keyframes like
  `@keyframes` (the same `sample_keyframes_into`, the same animatable
  properties) after CSS animations and transitions; a later effect wins.
- `ScriptSession::animation_overrides(at_seconds)` (`js/src/lib.rs`, empty
  in M1): E100-M4 returns the page's `element.animate()` effects there.
- `Page::apply_overrides` (`paint/src/lib.rs`): called in `Page::styles`
  and the container-query restyle; it asks the session today — E100-M3
  adds the SMIL effects on CSS properties there (`fill`, `opacity`,
  `transform` …). SMIL on non-CSS attributes (`x`, `width`, `d`, `points`,
  `viewBox` …) is M3's own design (e.g. sampled attribute values the SVG
  painter reads instead of the DOM's).
- `paint/src/svg_filter.rs`: `FilterGraph::build(doc, filter)` →
  `FilterGraph { primitives: Vec<FilterPrimitive> }`;
  `FilterPrimitive { kind: PrimitiveKind, inputs: Vec<FilterInput>, result,
  subregion }`; `PrimitiveKind::{GaussianBlur { std_dev }, Other(tag)}`;
  `FilterInput::{Previous, SourceGraphic, SourceAlpha, Other, Result}`.
  `display.rs` `svg_filter_blur` already goes through it (first blur only).
- Frame reuse: a page whose styled tree `is_static()` reuses frames across
  clock changes (`Page::render_changed`, E95). M3 / M4 must make pages with
  SMIL / script animations non-static (or the window shell won't repaint
  them).

## Milestones

Each milestone owns its files; tests go in `#[cfg(test)] mod e100_tests` at
the end of a file you own (or a new `paint/tests/e100_*.rs`). Each writes
`docs/design/E100-Mk.md` with a "C++ reference" section. WPT: run your lists
before and after with `--jobs 3` and your own `--port-offset` (M2 100, M3
200, M4 300, M5 400); `starfish wpt report <results> --baseline
tests/wpt/baseline` must show no regression in them.

| Milestone | Scope | Files | Done-when | Status |
|-----------|-------|-------|-----------|--------|
| **E100-M1** | **Plan** + interfaces above. | `style/src/lib.rs`, `paint/src/{svg_filter,lib,display}.rs`, `js/src/lib.rs`, docs | builds; render byte-identical | ✅ |
| **E100-M2** | **SVG filter primitives**: `feColorMatrix`, `feComponentTransfer`, `feOffset`, `feFlood`, `feBlend`, `feComposite`, `feMerge`, `feMorphology`, `feDropShadow`, `feTurbulence`, `feDisplacementMap`, `feImage`, `feTile`, `feConvolveMatrix` and lighting if cheap; `filterUnits` / `primitiveUnits`, the filter region and primitive subregions, `in` / `in2` / `result` wiring, `color-interpolation-filters` (linearRGB default); evaluated on an offscreen layer; `filter: url(#f)` on HTML elements and in CSS `filter` lists. | `paint/src/svg_filter.rs`, `paint/src/display.rs` / `raster.rs` (call sites only) | a pixel test per primitive; `ref:css_filter-effects` up | ✅ |
| **E100-M3** | **SMIL**: `<animate>`, `<set>`, `<animateTransform>`, `<animateMotion>` (`path`, `mpath`, `rotate`), sampled at the `--at` clock and the window clock: `begin` (offsets, `indefinite`; event-based if cheap), `dur`, `end`, `repeatCount`, `repeatDur`, `fill`, `values`, `from` / `to` / `by`, `keyTimes`, `keySplines`, `calcMode`, `additive`, `accumulate`; `SVGAnimationElement` basics (`beginElement`, `endElement`, `getStartTime`) if cheap. | `paint/src/smil.rs` (new), `paint/src/lib.rs` (`Page::apply_overrides` + the attribute hook) | render tests at two `--at` times; your new list's pass rate recorded | ✅ |
| **E100-M4** | **Web Animations API**: `element.animate(keyframes, options)`, `Animation` (`play`, `pause`, `finish`, `cancel`, `reverse`, `updatePlaybackRate`, `currentTime`, `startTime`, `playbackRate`, `playState`, `pending`, `finished` / `ready` promises, `onfinish` / `oncancel`), `KeyframeEffect` (`getKeyframes`, `setKeyframes`, `getTiming`, `getComputedTiming`, `updateTiming`, `target`), `document.timeline` (`DocumentTimeline.currentTime`), `document.getAnimations()` / `element.getAnimations()`, CSS animations / transitions exposed as `CSSAnimation` / `CSSTransition` (read-only is fine). Keyframe formats: array and property-indexed, `offset`, `easing`, `composite` (replace only). Timing: `delay`, `endDelay`, `fill`, `iterations`, `iterationStart`, `duration`, `direction`, `easing`. Sampled through `ScriptSession::animation_overrides`. | `js/src/dom/animation.rs` (new, + a `.js` shim if you like), `js/src/lib.rs` (`animation_overrides` body), `style/src/interpolate.rs` (public functions only if you need them) | `animate([{opacity: 0}, {opacity: 1}], 1000)` is half transparent at `--at 0.5` (test); `th:web-animations_api` (new) recorded; `css_css-animations` no regression | ✅ |
| **E100-M5** | **Canvas 2D**: `Path2D` (constructor from SVG path data / another path, `addPath`, all path methods), `fill` / `stroke` / `clip` / `isPointInPath` with a `Path2D`, `ImageData` / `createImageData` / `getImageData` / `putImageData` (dirty rect), `createPattern` (image, canvas; repeat modes), `toDataURL` / `toBlob` (PNG), `roundRect`, `ctx.filter` (CSS filter functions), `isPointInStroke`, `getTransform` / `setTransform(DOMMatrix)`, `resetTransform`, `reset`, missing state (`lineDash`, `imageSmoothingEnabled`, `globalCompositeOperation` modes). | `js/src/dom/canvas.rs`, `paint/src/raster.rs` (canvas replay only), `dom` `CanvasOp` if a new op is needed | `th:2dcontext` up; pixel tests | ✅ |
| **E100-M6** | **Integration**: `docs/examples/e100.html`, BENCH (filter cost), every WPT list against the baseline, `docs/WPT.md`, `docs/PARITY.md` SVG / animation / canvas rows, `docs/HANDOFF.md`. | docs | no regression | ✅ |

Common done-when (every milestone): `cargo test --workspace` passes with no
warnings; `tests/golden/demo.png` byte-identical; window smoke test exits
124; no WPT regression in the lists you ran. (Release `bench` is measured
at integration.)

## Results (M6)

M2–M5 integrated on `main` in the order M4, M3, M5, M2 (`8e317a5` …
`d324ddf`); `Page::apply_overrides` merges SMIL effects below the scripts'
ones. 2,707 tests pass. WPT was not rerun at integration (skipped by
decision); the milestone runs and the three accepted regressions are in
`docs/WPT.md` ("Epic 100 — milestone runs only"): `2dcontext` 36 → 589 /
634, `web-animations_api` 36 / 64 (new), `css_filter-effects` 81 → 82 / 131,
`svg_animations` 4 / 16 and 2 / 273 (new).

Fixed at integration: a worker still booting no longer counts as idle
(`98048e9`; debug workers on a machine at load 80 took over 3 s, more since
the canvas shim loads in them), and the worker round-trip test's fallback
timer is 9 s (`5d57753`).

Costs measured by the milestones: a drop shadow (blur + offset + merge) on
a 300×300 element 5.0 → 11.3 ms (a buffer per primitive, marked
`shortcut:`); pages without filters unchanged. Not measured: the per-frame
document clone on pages with SMIL; the release bench (deferred by the
user).

Known gaps: SMIL script API and event-based `begin` (most of
`th:svg_animations`), `getComputedStyle` of animated values, `Image()` /
`ImageBitmap` / `OffscreenCanvas`, CSS-only `color-interpolation-filters`.
Example: `docs/examples/e100.html` (png rendered with `--at 0.5`).

## Non-goals (deferred)

- WebGL / WebGPU / OffscreenCanvas in workers (plan non-goal).
- CSS `filter` functions on HTML beyond what exists (blur, brightness …) —
  only `url(#f)` is added.
- Scroll-driven animations, `ViewTimeline`.
- SMIL `discard`, `animateColor` (obsolete), wallclock / syncbase chains
  beyond simple `id.begin` if cheap.
