# Epic 234: view transitions

`css/css-view-transitions` of WPT: none of its tests ran. `document.startViewTransition()` was not there, so a page that uses it without asking first stopped at the error.

## How

| | |
|---|---|
| M1 | Selectors: `::view-transition`, `::view-transition-group()`, `-image-pair()`, `-old()`, `-new()` with a name, `*` and classes, and with `:only-child`; `:active-view-transition` and `:active-view-transition-type()`. |
| M2 | `starfish_dom::ViewTransition`: the pseudo-elements are nodes of the document that are in no tree (`Document::transition`). They match by what they originate from, the root element, and have boxes after those of the page. |
| M3 | `view-transition-name` (`auto` and `match-element`, too), `-class` and `-group`, which is only parsed. A name that the style sheet of a shadow tree gives is not one of the document's. `will-change: view-transition-name` makes a group. |
| M4 | The pictures (`crates/paint/src/transition.rs`) are display lists, so one that is shown larger is as sharp as the page. The elements that are taken are left out of the picture of the page. While the update callback runs the page goes on to show what it was. |
| M5 | `startViewTransition()` with a callback or `{ update, types }`, `ViewTransition`, `ViewTransitionTypeSet`, `document.activeViewTransition`. Animation frames wait while the rendering is suppressed; a callback that takes more than 4 seconds, another size of the window or two elements with one name skip the transition. |
| M6 | Animations of the pseudo-elements are those of the root element with a `pseudoElement`; `getComputedStyle()` of them, also while there are none; what is hit in a picture is the root element. |

WPT: 31,984 of 33,562 → 32,270 of 33,849. What passes was switched on, but for tentative tests. `iframe-and-main-frame-transition-old-main.html` passed as there was no transition, and fails now: see the frame in an old picture below.

## Not done

- Transitions between documents (`@view-transition`, `pagereveal`), `element.startViewTransition()`, nested groups (`view-transition-group` has no effect) and `CSSPseudoElement`.
- A frame in an old picture shows what the frame is now.
- A name on `::backdrop` is ignored.
- What is animated in the page goes on while the update callback runs.
- `getComputedStyle()` of a pseudo-element with two animations tells two durations where the style sheet has one.
- A page with a transition is styled in full at each change.
- Text in a picture that is moved by a part of a pixel, or through a layer, differs by one level of colour from the page: some reftests without a tolerance fail.
