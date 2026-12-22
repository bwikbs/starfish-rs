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
| reftest (125) | 51 → 108 | – |
| testharness (376) | 86 → 247 | 2,617 → 7,087 |

And the animation and interpolation tests of the other CSS and SVG modules:
reftests (190) 99 → 139, testharness (768) 286 → 424, subtests 31,021 → 47,791.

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
  - A page without a script keeps `apply_animations`. Both use the timing and
    the keyframe code of `style/src/animate.rs` now, so a keyframe's easing
    covers its own interval in both.
  - A test page (`render --wpt`) with `reftest-wait` is painted at the time it
    drops the class (`note_wait`), not at 0.
- **M2** `StyleWatch::update` also gives the properties that changed on an
  element with a transition for them, as computed text. `updateTransitions`
  in `animation.js` follows CSS Transitions 1 §3: keep, cancel, replace or
  reverse. (M14: the first styles anything reads are where it starts from.)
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
- **M8** `currentcolor` is known as such for the borders (`border_current`):
  `transition: all` starts one transition for a change of `color`, not eight.
  Animations are sorted by their place in the document (`native.order`), which
  is a total order also for elements that are in none.
- **M9** What animations cost a page.
  - One timer for all (`timer::wake`), set to the next moment one ends, starts,
    has an event or is ready to play. It is not among the page's 10,000
    callbacks; it has 30,000 steps of its own. `step` in `animation.js` does
    one event a call, so the promises of a listener run before the next event.
    An `animationiteration` comes at most once a frame (16 ms) for an animation.
  - A transition is a plain struct in `transition.rs` until a script asks for
    its object (`getAnimations()`, `event.animation`): `take` hands it over with
    all others of its element. An event nobody on its path listens to is not
    made (`heard`).
  - `StyleWatch::update` looks at the nodes that may have changed, in their
    place in the tree. `Document::written` has these since the last look.
- **M10** The animated values are put on the styled tree and taken off again
  (`apply_overrides`, `StyledTree::take_off`), for the animated elements alone:
  there is no second tree. The scripts' tree has them while something reads it.
  `Page` does the same with the tree of the frame before, so a frame of a page
  with a spinner is a restyle of the spinner, and often paint-only.
- **M12** The picture is of one moment, and a page has no other document than its
  last: the animations are those of the time asked for, or of the last change
  of the document when that is later (`Registry::settle`). A page with a script
  at time 0 shows what it became, as before, with the animations as they were
  then: a loader its script took away is gone.
- **M13** After 1,000 style change events for one host event there is one for
  each 16 ms of the clock, and none is left out.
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
| **E139-M7** | Integration. | | | ✅ |
| **E139-M8** | A total order of animations; `currentcolor` borders. | `js/src/dom/animation.js`, `style/src/{animate,cascade,computed}.rs` | `events_of_detached_elements_*` | ✅ |
| **E139-M9** | One timer for all animations; transitions without objects; look only where something changed. | `js/src/dom/{timer,transition,animation}.rs`, `dom/src/lib.rs` | `transitions_leave_the_page_its_timers`, `the_work_grows_with_*`, `an_iteration_event_a_frame` | ✅ |
| **E139-M10** | Sample what animates, when it is read or painted. | `style/src/animate.rs`, `js/src/dom/shown.rs`, `paint/src/{lib,mutation}.rs` | `only_what_animates_is_sampled_*`, `a_spinner_leaves_the_rest_alone` | ✅ |
| **E139-M11** | Keyframes with thousands of properties; `var()` in a custom one. | `style/src/animate.rs` | – | ✅ |
| **E139-M12** | The picture is of one moment. | `js/src/dom/animation.rs` | `the_picture_is_of_the_moment_*` | ✅ |
| **E139-M13** | No style change is left out. | `js/src/dom/animation.rs` | `a_late_style_change_counts` | ✅ |
| **E139-M14** | The before-change style is one that something read or showed. | `js/src/lib.rs` | `the_first_style_read_*` | ✅ |
| **E139-M15** | `clip-path` as text, elliptic corners. | `style/src/{serialize,animate}.rs` | `shapes_and_corners_*` | ✅ |
| **E139-M16** | Second review: a transition or an `animate()` without a change of the document is painted in the window; late listeners lose no `animationend`. | `engine/src/{shell,doc}.rs`, `paint/src/lib.rs`, `js/src/dom/animation.js` | `what_scripts_and_the_pointer_set_in_motion_*`, `late_listeners_*` | ✅ |
| **E139-M17** | A transition ends at the first whole ms that is not before its end. | `js/src/dom/transition.rs` | `a_reversed_linear_transition_ends` | ✅ |
| **E139-M18** | A child list that changed cascades the new children, and others only where a rule reads their place. | `style/src/restyle_mutation.rs` | `a_new_child_leaves_its_siblings`, `random_mutations_*` | ✅ |
| **E139-M19** | `commitStyles()` on a page without CSS animations. | `js/src/dom/animation.rs` | `styles_are_committed_*` | ✅ |
| **E139-M20** | A shadow root alone starts no style change events. | `js/src/dom/animation.rs` | `a_shadow_root_without_animations_*` | ✅ |
| **E139-M21** | A pseudo-element inherits what is animated. | `style/src/animate.rs` | `a_pseudo_element_inherits_*` | ✅ |
| **E139-M22** | Transforms in space (Epic 148) as values: transitions, `composite`. | `style/src/{animate,interpolate}.rs` | `transforms_in_space_*`, `transform-interpolation-perspective` | ✅ |

## Left

- A transition a script asked for (`getAnimations()`), and every CSS animation,
  is still a JavaScript object: about 0.2 ms each to start or to end.
- A child that comes or goes has the siblings cascaded again for which a rule
  about their place answers otherwise (E139-M23). For `:nth-last-child(2n)`, or a
  row put before others with `:nth-child(2n)`, these are half of them or all;
  with a `:has(+ …)` or `:has(~ …)` in the sheets it is always all.
- A page with a shadow root and an animation in CSS is cascaded as a whole for
  each frame in which its document changed (`restyle_mutation` has no shadow
  trees).
- Two `transform` lists of other functions, of which one leaves the plane, are
  mixed number by number of their matrices, not taken apart.
- `--at` before the last change of the document a script made shows the
  animations as of that change: earlier documents are not kept.
- `clip-path: path()` and `shape()` have no computed text, so they start no
  transition.
- A page without any script: a transition its `:hover` starts in the window
  still counts from the start of the page. Such a page has no script context,
  and making one costs about 90 ms of its load.
- Frames: the animations of a frame's scripts do not reach the picture
  (`sibling-iframe-timeline`, `getAnimations-iframe`).
- Scroll and view timelines, `animation-range`, animation triggers,
  `@starting-style`.
- `CSS.registerProperty` and the type of an `@property`: a custom property
  flips half way.
- `@keyframes` in a shadow tree (`animation-name-in-shadow-part*`), `revert` in
  a keyframe (it is the element's own value).
- Properties the engine does not compute cannot animate: `font-variation-settings`,
  `background-*` lists that `getComputedStyle` answers from the initial value,
  `clip`, `calc-size()`.
- An element moved within its parent keeps its transition, `currentcolor` is
  resolved before values are compared (`currentcolor-animation-001`).
- `getComputedStyle` of a pseudo-element that is not generated answers for the
  element (`KeyframeEffect/target`).
- Tests that passed because nothing moved and need a feature now:
  `currentcolor-animation-001`, `responsive/fontSize` (the default size of
  `monospace`), `rotate-transform-equivalent` and
  `transform-non-invertible-no-transition` (3D), `background-position-{x,y}-interpolation`
  (`transition: all` animates both axes as one), `css-display/animations/display-interpolation`.
