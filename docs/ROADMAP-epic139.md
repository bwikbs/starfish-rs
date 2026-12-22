# Roadmap — Epic 139: animations and transitions

Runs after Epics 133 to 138, beside Epics 140 to 144. CSS animations and
transitions were sampled by the render alone, from time 0 of the page. The
`Animation` objects a script got for them were copies: `cancel()`, a new
`currentTime` or `updateTiming()` changed nothing on screen, `getComputedStyle`
never saw an animated value, no transition started after the load, and no
`transitionend` or `animationend` was ever sent. Only 24 properties animated.

## Where it stands

Tests of `web-animations/`, `css/css-animations/`, `css/css-transitions/` and
`css/css-masking/clip-path/animations/` in the WPT checkout (all of them, not
only those in `tests/wpt/lists`), old binary → this epic:

| Kind | Tests passed | Subtests passed |
|---|---|---|
| reftest (125) | 51 → 106 | – |
| testharness (376) | 86 → 243 | 2,616 → 5,643 |

And the animation and interpolation tests of the other CSS and SVG modules:
reftests (190) 99 → 135, testharness (768) 286 → 414, subtests 31,021 → 47,663.

| Cause | Tests it stops, for example |
|---|---|
| a script's `Animation` of a CSS animation is a copy (M1) | `clip-path-animation-{cancel,initial,none,unset,revert,set-*}`, `CSSAnimation-*`, `event-dispatch`, `event-order` |
| no transition after the load, no events (M2) | `CSSTransition-*`, `events-00*`, `transitioncancel-*`, `properties-value-*` |
| 24 properties, no `composite`, matrices mixed by their numbers (M3) | `*-interpolation`, `*-composition`, `*-per-property-*` |
| no effect on a pseudo-element, `commitStyles()` without the value in between (M4) | `KeyframeEffect/target`, `commitStyles`, `getAnimations` |
| what an animation changes does not reach the cascade (M5) | `animation-base-response-*`, `animation-important-*`, `after-change-style-inherited` |
| lenient parsing of `animation-*`, `transition-*`, `@keyframes` (M6) | `parsing/*-invalid`, `animation-name-inline-style` |

## Design

- **M1** One owner. On a page with a script context `js/src/dom/animation.js`
  has every animation: CSS animations and transitions are real `Animation`
  objects in the same state machine as `element.animate()`. Each change goes
  to the `Registry` of `animation.rs` as plain data with the time it happened,
  which `overrides()` samples at the render's clock. `AnimationOverrides::css`
  tells `Page` that these are among them, so it does not sample them itself.
  - *Style change events*: `animation::flush` runs before a script reads a
    style or a box, and `animation::frame` before the script clock moves on
    (`animation_frame` in `js/src/lib.rs`): once nothing is left to run at a
    time, the page counts as shown. `StyleWatch` (`style/src/animate.rs`)
    compares the styles with those of the event before and names the elements
    whose list of animations is another; only then JavaScript runs.
  - `DomState::sampled` is the styled tree with the animations at the script
    clock: what `getComputedStyle` and the geometry members read.
  - A page without a script keeps `apply_animations`. Both use the timing and
    the keyframe code of `style/src/animate.rs` now, so a keyframe's easing
    covers its own interval in both.
  - A test page (`render --wpt`) with `reftest-wait` is painted at the time it
    drops the class (`note_wait`), not at 0.
- **M2** `StyleWatch::update` also gives the properties that changed on an
  element with a transition for them, as computed text. `updateTransitions`
  in `animation.js` follows CSS Transitions 1 §3: keep, cancel, replace or
  reverse. The scripts' first change is compared with the page as parsed.
  Events are worked out once per frame from the phase before and after, and
  sorted (`eventsOf`, `sendEvents`).
- **M3** `mix` (`animate.rs`): colours, lengths, shadows, filters, transforms
  and shapes have their own code; every other property is mixed as text: the
  computed values of both ends are cut into numbers, colours and the rest, and
  when the rest is equal the numbers are mixed (`mix_text`). Otherwise the
  value flips half way. `add` does the same for `composite: add | accumulate`.
  Matrices are taken apart first (CSS Transforms 1 §12.3).
- **M4** `pseudoElement` for `::before`, `::after`, `::marker`; `commitStyles()`
  asks for the value of the whole effect stack up to the animation.
- **M5** `cascade_animated`: when an animated property is inherited, sizes the
  font, is a custom property, or has an `!important` declaration, the element
  and what is under it are cascaded again with the animated values as
  declarations of their own origins, between the normal and the `!important`
  ones (transitions: above all).
- **M6** Grammar for the longhands and shorthands; an `animation-name` may be a
  colour name; `transition-property: none` is not the initial `all`.

## Milestones

| # | What | Files | Check | Status |
|---|---|---|---|---|
| **E139-M1** | CSS animations are the scripts' objects; the time of a test's picture. | `js/src/dom/animation.{js,rs}`, `js/src/dom/{shown,computed,geometry,timer}.rs`, `js/src/lib.rs`, `style/src/animate.rs`, `paint/src/{lib,mutation,nojs}.rs`, `cli/src/main.rs` | `clip-path-animation-*`, `CSSAnimation-*` | ✅ |
| **E139-M2** | Transitions at every style change; animation and transition events. | the same, `js/src/dom/interfaces.js` | `CSSTransition-*`, `events-*` | ✅ |
| **E139-M3** | Any property animates; `composite`; decomposed matrices. | `style/src/{animate,interpolate,serialize,svg}.rs`, `js/src/dom/svg.rs` | `*-interpolation`, `*-composition` | ✅ |
| **E139-M4** | Pseudo-element targets, `commitStyles()`, replaced animations. | `js/src/dom/animation.{js,rs}` | `KeyframeEffect/target`, `commitStyles` | ✅ |
| **E139-M5** | Animated values in the cascade. | `style/src/{animate,cascade,lib}.rs` | `animation-base-response-*` | ✅ |
| **E139-M6** | Parsing. | `style/src/{grammar,properties}.rs`, `css/src/parser.rs`, `js/src/dom/sheets.js` | `parsing/*` | ✅ |
| **E139-M7** | Integration. | | | |

## Left

- A page without any script: a transition its `:hover` starts in the window
  still counts from the start of the page. Such a page has no script context,
  and making one costs about 90 ms of its load.
- Frames: the animations of a frame's scripts do not reach the picture, and a
  frame's timers run ahead of the page's clock (`sibling-iframe-timeline`,
  `getAnimations-iframe`, `transition-in-iframe`).
- Scroll and view timelines, `animation-range`, animation triggers,
  `@starting-style`.
- `CSS.registerProperty` and the type of an `@property`: a custom property
  flips half way.
- `@keyframes` in a shadow tree (`animation-name-in-shadow-part*`), `revert` in
  a keyframe (it is the element's own value).
- Properties the engine does not compute cannot animate: `font-variation-settings`,
  `background-*` lists that `getComputedStyle` answers from the initial value,
  3D transforms, `rotate` about an axis, `clip`, `calc-size()`.
- `transform` on an SVG element is still not read by the painter
  (`svg-transform-animation`).
- An element moved within its parent keeps its transition, `currentcolor` is
  resolved before values are compared (`currentcolor-animation-001`).
- `getComputedStyle` of a pseudo-element that is not generated answers for the
  element (`KeyframeEffect/target`).
- `properties-value-001`, `-inherit-001` and `-inherit-002` (560 subtests each)
  run out of the runner's 20 seconds.
- Tests that passed because nothing moved and need a feature now:
  `currentcolor-animation-001`, `responsive/fontSize` (the default size of
  `monospace`), `rotate-transform-equivalent` and
  `transform-non-invertible-no-transition` (3D), `background-position-{x,y}-interpolation`
  (`transition: all` animates both axes as one), `css-display/animations/display-interpolation`.
