# WPT baseline

Web Platform Tests pass rates of starfish-rs, measured with `starfish wpt`
(Epic 97). The lists are the C++ starfish lists (`tests/wpt/lists/`, from
bwikbs/starfish `bfb7295`); WPT is pinned at
`1c48107720ef32bd1192d19d92ed5f80c9b625d0`.

## Running

```sh
tools/wpt/fetch.sh                        # pinned WPT into target/wpt (or set WPT_DIR)
cargo build --release
./target/release/starfish wpt run tests/wpt/lists/testharness/dom_basic.res --jobs 6
./target/release/starfish wpt report tests/wpt/results --baseline tests/wpt/baseline
```

- `run` starts `wpt serve` for the list (`--port-offset N` moves its ports when
  another server holds 8000; `--no-serve` uses a running one) and writes
  `tests/wpt/results/<kind>/<list>.json` (not committed).
- `report` prints pass / total per list and kind; with `--baseline` it lists
  every test (or testharness subtest) that passed in the baseline and does not
  now, and exits 1 if there is one. Every epic's integration milestone runs
  the lists it touched (or all of them) against `tests/wpt/baseline/`, then
  refreshes the baseline in the same commit.
- All lists: a loop over `tests/wpt/lists/*/*.res` (as `.github/workflows/wpt-nightly.yml`
  does); ≈ 1 h with `--jobs 6` on the development PC.

## Lists for builds with features (Epic 106)

`tests/wpt/features/` holds lists for APIs behind Cargo features. They sit
outside `lists/`, so the nightly default build does not run them. Run one
with a build that has the feature, giving the kind:
`cargo build --release --features idb`, then
`starfish wpt run tests/wpt/features/indexeddb.res --kind testharness`.

| List | Feature | Tests | Subtests | Run |
|---|---|---|---|---|
| `indexeddb.res` (all 223 window tests of `IndexedDB/`) | `idb` | 189 / 223 | 1,511 / 1,563 (96.7 %) | E106-M2, 2026-12-18, `--jobs 3 --timeout 30` |
| `webcrypto.res` (the 93 tests of `lists/testharness/webcrypto.res`) | `webcrypto` | 41 / 93 | 24,247 / 27,359 (88.6 %) | E106-M3, 2026-12-18, `--jobs 3 --timeout 60` |

What still fails is in `docs/design/E106-M2.md` and `docs/design/E106-M3.md`.

## Epic 173 — a faster script engine (2026-12-25, release, `--jobs 6`, three lists at a time)

All 343 lists: as before, nothing lost.

## Epic 172 — `Intl` in forty languages (2026-12-25, release, `--jobs 6`, three lists at a time)

All 343 lists: as before, nothing lost.

## Epic 171 — heavy sites (2026-12-25, release, `--jobs 6`, three lists at a time)

All 343 lists: as before, nothing lost.

## Epic 170 — found on forty sites (2026-12-25, release, `--jobs 6`, three lists at a time)

All 343 lists: as before, nothing lost. (`focus-within-013` has a frame that is not found; its error page shows now, in the test and its reference.)

## Epic 169 — our scripts are compiled once (2026-12-25, release, `--jobs 6`, three lists at a time)

All 343 lists: as before, nothing lost. (`wpt serve` did not start for `reftest/css_css-paint-api`; that list ran again alone.)

## Epic 168 — what errors say (2026-12-25, release, `--jobs 6`, three lists at a time)

All 343 lists: as before, nothing lost. The names of some `webaudio` subtests have an error's message in them, so
those baselines are new.

## Epic 167 — the window of a frame (2026-12-24, release, `--jobs 6`, three lists at a time)

All 343 lists: nothing lost, six tests more (`html_postmessage` passes whole, 32 of 32).

## Epic 166 — windows of other origins (2026-12-24, release, `--jobs 6`, three lists at a time)

All 343 lists: nothing lost; `html_iframe` has one test more (62 of 102).

## Epic 165 — WebAssembly (2026-12-24, release, `--jobs 6`, three lists at a time)

Three new lists: `wasm_jsapi` 58 of 164 tests, `wasm_webapi` 27 of 56, `wasm_serialization` 9 of 26 (29 of 60). The other 340: as before, nothing lost.

## Epic 164 — only what has another answer (2026-12-24, release, `--jobs 6`, three lists at a time)

All 340 lists, with the last build: as before, nothing lost (testharness 3,738 of 4,559, reftests 8,533 of 8,967,
testdriver 448 of 1,324, crashtests 1,435 of 1,436).

## Epic 163 — a change styles what it changes (2026-12-24, release, `--jobs 6`, three lists at a time)

All 340 lists, with the last build: as before, nothing lost (testharness 3,738 of 4,559, reftests 8,533 of 8,967,
testdriver 448 of 1,324, crashtests 1,435 of 1,436).

## Epic 162 — loads beside each other (2026-12-24, release, `--jobs 6`, three lists at a time)

All 340 lists, with the last build: testharness 3,729 → 3,738 of 4,559, nothing lost. Reftests (8,533 of 8,967),
testdriver (448 of 1,324) and crashtests (1,435 of 1,436) are as before. (In one run `css_css-flexbox` lost its
last 12 tests, each after 5 to 10 ms: its server was gone. It passed 88 of 88 in the three runs after that.)

| List | Testharness |
|---|---|
| `html_basic` | 492 → 500 / 566 |
| `xhr_basic` | 126 → 127 / 141 |

## Epic 161 — ports, channels and clocks of workers (2026-12-24, release, `--jobs 6`, three lists at a time)

All 340 lists, 4,559 testharness tests among them: 3,712 → 3,729, nothing lost. Reftests (8,533 of 8,967),
testdriver (448 of 1,324) and crashtests (1,435 of 1,436) are as before. Epics 156 to 160 did not run 64 of
the testharness lists and the crashtests; one test had been lost there, by Epic 157
(`unexpected-self-properties.worker.html`: `XPathEvaluator` in a worker), and passes again. The five lists
that changed ran again with the last build.

| List | Testharness |
|---|---|
| `html_postmessage` | 27 → 29 / 32 |
| `webmessaging_channel` | 84 → 88 / 95 |
| `websocket` | 256 → 258 / 261 |
| `worker` | 109 → 116 / 128 |
| `xhr_basic` | 124 → 126 / 141 |

Run every list as `ls tests/wpt/lists/*/*.res` gives them, and count the results.

## Epic 160 — missing images and the text of SVG (2026-12-24, release, `--jobs 6`, three lists at a time)

The 14 testdriver lists, 79 testharness lists of CSS, DOM, SVG, selection and events, and the reftests.
(Not all lists, as this said at first: 64 of testharness, those of fetch, XHR, workers and
messaging among them, and the crashtests were left out. They ran with Epic 161.)
Testdriver is as before (448 tests), testharness 2,188 →
2,189 (`css_css-sizing`, 26 → 27 of 30). Reftests are 8,535 → 8,533 of 8,967: one won
(`blocked-by-csp`), three lost. Those passed because the stroke of text and the colour of a `<tspan>` were
not drawn: `svg-text-selection-stroke-only` and `-transparent-background` need the `stroke` of
`::selection`, `svg/text/reftests/first-letter.svg` needs `::first-letter` in SVG.

| List | Reftests |
|---|---|
| `css_css-pseudo` | 81 → 79 / 96 |
| `html` | 418 → 419 / 471 |
| `svg` | 157 → 156 / 177 |

## Epic 159 — controls and inline boxes as in Chrome (2026-12-24, release, `--jobs 6`, three lists at a time)

The 14 testdriver lists, 79 testharness lists of CSS, DOM, SVG, selection and events, and the reftests.
(Not all lists, as this said at first: 64 of testharness, those of fetch, XHR, workers and
messaging among them, and the crashtests were left out. They ran with Epic 161.)
Testdriver is as before (448 tests), testharness 2,189 →
2,188 (`css/cssom/resolved-border-width.html`: the border of a native checkbox). Reftests are 8,519 → 8,535
of 8,967. Two that passed do not: `transform-input-009` by five pixels of a rounded corner, and
`compute-kind-widget-no-fallback-props-001`, which differs from its reference in Chrome, too.

| List | Reftests |
|---|---|
| `css_CSS2` | 2,862 → 2,871 / 2,936 |
| `css_css-text` | 556 → 562 / 607 |
| `css_css-transforms` | 357 → 356 / 362 |
| `css_css-ui` | 500 → 499 / 500 |
| `css_css-writing-modes` | 57 → 58 / 67 |
| `css_selectors` | 79 → 81 / 81 |

## Epic 158 — text as wide as in Chrome (2026-12-24, release, `--jobs 6`, three lists at a time)

The 14 testdriver lists, 79 testharness lists of CSS, DOM, SVG, selection and events, and the reftests.
(Not all lists, as this said at first: 64 of testharness, those of fetch, XHR, workers and
messaging among them, and the crashtests were left out. They ran with Epic 161.)
The first two are as before (448 and 2,189 tests).
Reftests are 8,523 → 8,519 of 8,967: 12 won, 16 lost. Of the lost ones 14 differ from their references
in Chrome, too, when text is in Liberation Serif: a line of it is 18px high and its letters 17px
(`block-in-inline-001`, `-002`, `display-008`, `-009`, `inline-formatting-context-005`,
`first-letter-001`), a space is 4px wide (four `css1/c55*-003`), or letters are kerned in one of the two
pages only (`color-applies-to-005`, `-006`, `text-transform-capitalize-034`, `text-underline-offset-calc`).
The other two, `floats-036` and `li-insert-child`, have one to four pixels where letters of two texts
overlap.

| List | Reftests |
|---|---|
| `css_CSS2` | 2,869 → 2,862 / 2,936 |
| `css_css-lists` | 37 → 36 / 43 |
| `css_css-pseudo` | 80 → 81 / 96 |
| `css_css-text` | 557 → 556 / 607 |
| `css_css-text-decor` | 72 → 71 / 78 |
| `css_css-writing-modes` | 55 → 57 / 67 |
| `html` | 415 → 418 / 471 |

## Epic 157 — what library apps ask for (2026-12-24, release, `--jobs 6`, three lists at a time)

The 14 testdriver lists and 79 testharness lists of CSS, DOM, SVG, selection and events, and a new one
of XPath. Nothing that passed before fails now; 8,224 reftests that passed look the same.

| List | Kind | Tests | Subtests |
|---|---|---|---|
| `dom_events` | testdriver | 53 → 54 / 98 | 75 → 76 |
| `editing` | testdriver | 127 → 127 / 463 | 6,471 → 6,479 |
| `pointerevents` | testdriver | 37 → 44 / 229 | 201 → 223 |
| `selection` | testdriver | 13 → 14 / 26 | 103 → 104 |
| `uievents` | testdriver | 27 → 31 / 52 | 116 → 121 |
| `dom_basic` | testharness | 151 → 155 / 179 | 1,487 → 1,495 |
| `domxpath` | testharness | 29 / 32 | 1,141 |
| `html_iframe` | testharness | 60 → 61 / 102 | 436 → 437 |
| `svg_animations` | testharness | 186 → 187 / 273 | 195 → 213 |

## Epic 156 — where the pointer is (2026-12-24, release, `--jobs 6`, three lists at a time)

The 14 testdriver lists and 79 testharness lists of CSS, DOM, SVG, selection and events. Nothing that
passed before fails now; 8,224 reftests that passed look the same.

| List | Kind | Tests | Subtests |
|---|---|---|---|
| `css_css-flexbox` | testharness | 87 → 88 / 88 | 230 → 231 |
| `css_css-sizing` | testharness | 26 → 26 / 30 | 101 → 105 |
| `css_css21_dev_basic` | testharness | 35 → 37 / 37 | 43 → 49 |
| `css_cssom-view` | testharness | 35 → 38 / 41 | 285 → 291 |
| `css_scrolling` | testdriver | 5 → 6 / 89 | 16 → 17 |
| `html_interactive-elements` | testdriver | 34 → 34 / 49 | 272 → 273 |
| `pointerevents` | testdriver | 34 → 37 / 229 | 197 → 201 |
| `selection` | testdriver | 12 → 13 / 26 | 102 → 103 |
| `uievents` | testdriver | 25 → 27 / 52 | 114 → 116 |

## Epic 139–155 — every list (2026-12-23, release, `--jobs 6`, three lists at a time)

All that came after Epic 144 (`docs/ROADMAP-epic139.md`, `-epic143.md`, `-epic145.md` to
`-epic155.md`), and the repairs of what this run found broken. The 65 lists that changed are
copied into `tests/wpt/baseline/`.

| Kind | Tests | Subtests |
|---|---|---|
| crashtest | 1,435 → 1,435 / 1,436 | – |
| reftest | 8,398 → 8,523 / 8,967 | – |
| testdriver | 394 → 428 / 1,324 | 8,603 → 8,740 |
| testharness | 3,416 → 3,673 / 4,529 | 64,855 → 65,490 |

What passed before and does not now:

- `caption-cyclic-percentage` (`min-width`): `calc(100px + 0%)` on a caption counts as nothing.
- `select-picker-option-animation-reopens`: `getAnimations()` finds none on an option of an open
  `base-select`; not looked into.
- `dialog-popover-closedby-complex`: two subtests with a modal dialog in slots; 17 others are new.
- `column-pseudo-background-color`, `scroll-timelines/custom-property`, `input-image-content`:
  they passed by chance. They need `::column`, `animation-timeline: scroll()` and `content: url()` on
  an `<input>`, which are not there.

| List | Kind | Tests | Subtests |
|---|---|---|---|
| `css_CSS2` | reftest | 2853 → 2869 / 2936 | – |
| `css_css-animations` | reftest | 3 → 6 / 6 | – |
| `css_css-borders` | reftest | 21 → 22 / 23 | – |
| `css_css-color-adjust` | reftest | 9 → 11 / 13 | – |
| `css_css-color` | reftest | 134 → 135 / 139 | – |
| `css_css-contain` | reftest | 169 → 171 / 175 | – |
| `css_css-display` | reftest | 88 → 89 / 93 | – |
| `css_css-fonts` | reftest | 93 → 104 / 107 | – |
| `css_css-images` | reftest | 73 → 90 / 99 | – |
| `css_css-masking` | reftest | 161 → 165 / 174 | – |
| `css_css-multicol` | reftest | 78 → 77 / 79 | – |
| `css_css-nesting` | reftest | 5 → 7 / 7 | – |
| `css_css-overflow` | reftest | 125 → 129 / 137 | – |
| `css_css-position` | reftest | 95 → 101 / 108 | – |
| `css_css-transforms` | reftest | 332 → 357 / 362 | – |
| `css_css-will-change` | reftest | 11 → 12 / 12 | – |
| `css_cssom` | reftest | 4 → 6 / 8 | – |
| `html` | reftest | 397 → 415 / 471 | – |
| `scroll-animations` | reftest | 1 → 0 / 1 | – |
| `svg` | reftest | 150 → 157 / 177 | – |
| `svg_animations` | reftest | 7 → 11 / 16 | – |
| `css_selectors` | testdriver | 11 → 31 / 56 | 106 → 152 |
| `dom_events` | testdriver | 52 → 53 / 98 | 70 → 75 |
| `editing` | testdriver | 127 → 127 / 463 | 6,458 → 6,471 |
| `html_forms` | testdriver | 28 → 31 / 98 | 67 → 93 |
| `html_interaction` | testdriver | 11 → 13 / 34 | 44 → 47 |
| `html_interactive-elements` | testdriver | 30 → 34 / 49 | 243 → 272 |
| `selection` | testdriver | 11 → 12 / 26 | 96 → 102 |
| `uievents` | testdriver | 22 → 25 / 52 | 105 → 114 |
| `2dcontext` | testharness | 598 → 621 / 634 | 766 → 802 |
| `cors` | testharness | 11 → 12 / 13 | 258 → 259 |
| `csp` | testharness | 61 → 70 / 76 | 81 → 90 |
| `css_css-animations` | testharness | 13 → 19 / 19 | 45 → 63 |
| `css_css-color-4_dev_basic` | testharness | 19 → 21 / 24 | 868 → 871 |
| `css_css-fonts` | testharness | 7 → 9 / 10 | 66 → 70 |
| `css_css-images` | testharness | 1 → 3 / 3 | 34 → 45 |
| `css_css-logical` | testharness | 50 → 51 / 51 | 477 → 481 |
| `css_css-position` | testharness | 58 → 59 / 60 | 166 → 167 |
| `css_css-sizing` | testharness | 24 → 26 / 30 | 99 → 101 |
| `css_css-tables` | testharness | 29 → 29 / 32 | 70 → 69 |
| `css_css-transforms` | testharness | 11 → 13 / 15 | 53 → 59 |
| `css_css-transitions` | testharness | 9 → 20 / 21 | 63 → 85 |
| `css_css-values` | testharness | 21 → 22 / 32 | 946 → 966 |
| `css_css-variables` | testharness | 13 → 13 / 16 | 51 → 53 |
| `css_cssom-view` | testharness | 33 → 35 / 41 | 264 → 285 |
| `css_cssom` | testharness | 39 → 41 / 54 | 126 → 129 |
| `css_selectors-4_dev_basic` | testharness | 25 → 26 / 27 | 94 → 97 |
| `css_shadow_basic` | testharness | 19 → 20 / 22 | 26 → 27 |
| `custom-elements` | testharness | 20 → 21 / 24 | 140 → 141 |
| `dom_basic` | testharness | 149 → 151 / 179 | 1,485 → 1,487 |
| `fetch_basic` | testharness | 53 → 56 / 61 | 955 → 969 |
| `fullscreen` | testharness | 3 → 4 / 5 | 4 → 5 |
| `html_basic` | testharness | 370 → 494 / 568 | 2,908 → 3,106 |
| `html_details` | testharness | 5 → 8 / 8 | 64 → 76 |
| `html_iframe` | testharness | 47 → 60 / 102 | 421 → 436 |
| `html_media_muted` | testharness | 0 → 1 / 1 | 0 → 16 |
| `mixed-content` | testharness | 3 → 7 / 7 | 35 → 43 |
| `referrer-policy` | testharness | 6 → 14 / 17 | 84 → 140 |
| `selection_api` | testharness | 4 → 5 / 22 | 112 → 114 |
| `shadow_dom_basic` | testharness | 29 → 30 / 32 | 243 → 244 |
| `svg_animations` | testharness | 183 → 186 / 273 | 193 → 195 |
| `url` | testharness | 6 → 11 / 11 | 35 → 46 |
| `web-animations_api` | testharness | 37 → 47 / 64 | 1,076 → 1,191 |
| `worker` | testharness | 104 → 109 / 128 | 239 → 251 |
| `xhr_basic` | testharness | 121 → 124 / 141 | 650 → 653 |

## Epic 140–142, 144 — every list (2026-12-23, release, `--jobs 6`)

Inline text and its spacing, writing modes with grid and flex, fragmentation and
containment, DOM and network APIs (`docs/ROADMAP-epic140.md`, `-epic141.md`,
`-epic142.md`, `-epic144.md`), and the two fixes after them (#22, #23), one run
for all; the lists with columns again after #23. The 37 lists that changed
(`css_css-align` for the worse) are copied into
`tests/wpt/baseline/`: 337 more tests pass and 503 more subtests.

| List | Kind | Tests |
|---|---|---|
| `css_CSS2` | reftest | 2848 → 2853 / 2936 |
| `css_css-align` | reftest | 10 → 9 / 14 |
| `css_css-break` | reftest | 21 → 33 / 34 |
| `css_css-contain` | reftest | 158 → 169 / 175 |
| `css_css-flexbox` | reftest | 499 → 512 / 517 |
| `css_css-gaps` | reftest | 11 → 13 / 16 |
| `css_css-grid` | reftest | 189 → 201 / 222 |
| `css_css-inline` | reftest | 37 → 40 / 51 |
| `css_css-logical` | reftest | 0 → 4 / 5 |
| `css_css-multicol` | reftest | 67 → 78 / 79 |
| `css_css-overflow` | reftest | 120 → 125 / 137 |
| `css_css-ruby` | reftest | 28 → 29 / 37 |
| `css_css-text` | reftest | 479 → 557 / 607 |
| `css_css-writing-modes` | reftest | 53 → 55 / 67 |
| `css_scrolling` | testdriver | 5 → 5 / 89; subtests 15 → 16 |
| `css_css-box` | testharness | 26 → 28 / 29; subtests 218 → 222 |
| `css_css-flexbox` | testharness | 77 → 87 / 88; subtests 204 → 230 |
| `css_css-flexbox-1_dev_basic` | testharness | 70 → 71 / 71; subtests 70 → 71 |
| `css_css-grid` | testharness | 51 → 53 / 53; subtests 167 → 171 |
| `css_css-overflow` | testharness | 15 → 20 / 24; subtests 43 → 54 |
| `css_css-tables` | testharness | 28 → 29 / 32; subtests 68 → 70 |
| `css_css-text` | testharness | 97 → 116 / 122; subtests 846 → 911 |
| `css_css-writing-modes` | testharness | 5 → 6 / 6; subtests 13 → 15 |
| `css_shadow_basic` | testharness | 18 → 19 / 22; subtests 25 → 26 |
| `custom-elements` | testharness | 6 → 20 / 24; subtests 64 → 140 |
| `dom_abort` | testharness | 3 → 5 / 5; subtests 35 → 37 |
| `dom_basic` | testharness | 143 → 149 / 179; subtests 1469 → 1485 |
| `dom_parsing_basic` | testharness | 4 → 6 / 9; subtests 74 → 80 |
| `encoding_api` | testharness | 18 → 18 / 23; subtests 11750 → 11763 |
| `fetch_basic` | testharness | 45 → 53 / 61; subtests 923 → 955 |
| `html_basic` | testharness | 356 → 369 / 566; subtests 2890 → 2904 |
| `html_iframe` | testharness | 39 → 47 / 102; subtests 404 → 421 |
| `mixed-content` | testharness | 2 → 3 / 7; subtests 34 → 35 |
| `shadow_dom_basic` | testharness | 28 → 29 / 32; subtests 242 → 243 |
| `streams` | testharness | 0 → 13 / 13; subtests 0 → 96 |
| `websocket` | testharness | 198 → 256 / 261; subtests 636 → 707 |
| `xhr_basic` | testharness | 110 → 121 / 141; subtests 609 → 650 |

Lost:

- reftests, 11, each explained under "Left" in the roadmap of its epic:
  `word-break-normal-ja-004`, `available-size-011` (140);
  `row-subgrid-grid-gap-010`, `-011`, `margin-collapse-vrl-034`,
  `text-combine-upright-compression-005`, `ruby-intra-level-whitespace-003`,
  `ruby-justification-001`, `ruby-line-break-suppression-005`,
  `ruby-reflow-001-transparentruby` (141);
  `align-content-block-overflow-000` (142).
- Not in the new baseline, as they should pass:
  `web-animations/…/update-and-send-events-replacement` (34 subtests), since in
  a frame inside a frame `Animation.finished` never settles after Epic 144
  (Epic 139 rewrites that clock); the crashtest
  `CSS2/floats/crashtests/firefox-bug-1904428` (columns on nearly every
  element) takes about 19 s on a loaded machine, 0.1 s before Epic 142; and
  `css-grid/parsing/grid-template-columns-crash` takes 34 s, as it did before,
  so whether it ends in the 20 s is up to the machine.

## Epic 133–138 — every list (2026-12-22, release, `--jobs 6`)

Six areas worked on at once: floats and static positions, inline text,
sizing, selectors and shadow trees, SVG, painting effects
(`docs/ROADMAP-epic133.md` to `-epic138.md`), one run for all. Every
crashtest, testharness, testdriver and reftest list run; eight lists again
with the fixes of the integration. The 40 that changed are copied into
`tests/wpt/baseline/` (some tests are in two lists):

| List | Kind | Tests |
|---|---|---|
| `css_CSS2` | reftest | 2781 → 2848 / 2936 |
| `css_compositing` | reftest | 17 → 19 / 21 |
| `css_css-align` | reftest | 9 → 10 / 14 |
| `css_css-backgrounds` | reftest | 298 → 306 / 321 |
| `css_css-borders` | reftest | 20 → 21 / 23 |
| `css_css-break` | reftest | 20 → 21 / 34 |
| `css_css-color` | reftest | 133 → 134 / 139 |
| `css_css-display` | reftest | 79 → 88 / 93 |
| `css_css-flexbox` | reftest | 487 → 499 / 517 |
| `css_css-grid` | reftest | 177 → 189 / 222 |
| `css_css-masking` | reftest | 153 → 161 / 174 |
| `css_css-namespaces` | reftest | 3 → 8 / 8 |
| `css_css-nesting` | reftest | 4 → 5 / 7 |
| `css_css-overflow` | reftest | 116 → 120 / 137 |
| `css_css-position` | reftest | 83 → 95 / 108 |
| `css_css-pseudo` | reftest | 79 → 80 / 96 |
| `css_css-ruby` | reftest | 29 → 28 / 37 |
| `css_css-shadow` | reftest | 30 → 44 / 48 |
| `css_css-sizing` | reftest | 265 → 280 / 288 |
| `css_css-tables` | reftest | 75 → 76 / 82 |
| `css_css-text-decor` | reftest | 63 → 72 / 78 |
| `css_css-text` | reftest | 460 → 479 / 607 |
| `css_css-values` | reftest | 57 → 58 / 69 |
| `css_css-will-change` | reftest | 10 → 11 / 12 |
| `css_css-writing-modes` | reftest | 45 → 53 / 67 |
| `css_filter-effects` | reftest | 110 → 122 / 131 |
| `css_mediaqueries` | reftest | 7 → 8 / 8 |
| `css_selectors` | reftest | 65 → 79 / 81 |
| `html` | reftest | 394 → 397 / 471 |
| `mathml` | reftest | 94 → 96 / 99 |
| `svg` | reftest | 95 → 150 / 177 |
| `svg_animations` | reftest | 5 → 7 / 16 |
| `editing` | testdriver | 127 → 127 / 463; subtests 6446 → 6458 |
| `css_css-flexbox-1_dev_basic` | testharness | 69 → 70 / 71; subtests 69 → 70 |
| `css_css-flexbox` | testharness | 76 → 77 / 88; subtests 203 → 204 |
| `css_css-sizing` | testharness | 23 → 24 / 30; subtests 96 → 99 |
| `css_css21_dev_basic` | testharness | 34 → 35 / 37; subtests 42 → 43 |
| `css_shadow_basic` | testharness | 15 → 18 / 22; subtests 21 → 25 |
| `html_basic` | testharness | 355 → 356 / 566; subtests 2882 → 2890 |
| `svg_animations` | testharness | 182 → 183 / 273; subtests 192 → 193 |

Lost, 3:

- `css-ruby/empty-ruby-text-container-float`: `<rtc>` is laid out in the
  ruby base, where its float counts in the width since E133-M6.
- `svg/shapes/reftests/pathlength-004b`: `<script href>` in SVG is not
  loaded, so its script does not run; `pathLength` was ignored on both sides.
- `svg/painting/marker-005`: 21 pixels of anti-aliasing.

## Epic 131, 132 — every list (2026-12-22, release, `--jobs 6`)

Anonymous inline tables and static positions in flex and grid containers
(`docs/ROADMAP-epic131.md`, `docs/ROADMAP-epic132.md`), one run for both.
Every crashtest, testharness, testdriver and reftest list run at E132-M1;
the lists below run again with the fixes of the integration. The 7 that
changed are copied into `tests/wpt/baseline/`:

| List | Kind | Tests |
|---|---|---|
| `css_CSS2` | reftest | 2766 → 2781 / 2936 (Epic 131) |
| `css_css-grid` | reftest | 163 → 177 / 222 |
| `css_css-flexbox` | reftest | 480 → 487 / 517 |
| `css_css-align` | reftest | 8 → 9 / 14 |
| `css_css-display` | reftest | 78 → 79 / 93 |
| `css_css-flexbox` | testharness | 75 → 76 / 88 |
| `css_css-grid` | testharness | 50 → 51 / 53 |

Lost: `grid-lanes/alignment/column-overflow-alignment-001`, which passed by
accident (`grid-lanes` is not supported; its reference, a grid, now aligns
as `unsafe` and `safe` say). The machine was building six other trees
meanwhile: `grid-template-columns-crash` (35–44 s and 4.7 GB on its own)
and the `idlharness` of WebCryptoAPI timed out, with the binary of Epic 130
just as with this one, so their lists are left as they were.

## Epic 130 — every list (2026-12-22, release, `--jobs 6`)

Body margin attributes (`docs/ROADMAP-epic130.md`). Every crashtest,
testharness, testdriver and reftest list run, no loss; the one that changed
is copied into `tests/wpt/baseline/`:

| List | Kind | Tests |
|---|---|---|
| `html` | reftest | 384 → 394 / 471 |

The 10 are `html/rendering/non-replaced-elements/the-page/body-margin-*`
and `iframe-marginwidth-marginheight`.

## Epic 129 — every list (2026-12-22, release, `--jobs 6`)

`TestRendered` (`docs/ROADMAP-epic129.md`). Every crashtest, testharness,
testdriver and reftest list run, no loss; the 5 that changed are copied
into `tests/wpt/baseline/`:

| List | Kind | Tests |
|---|---|---|
| `css_css-contain` | reftest | 155 → 158 / 175 |
| `css_css-transforms` | reftest | 330 → 332 / 362 |
| `html` | reftest | 383 → 384 / 471 |
| `css_css-lists` | reftest | 36 → 37 / 43 |
| `mathml` | reftest | 93 → 94 / 99 |

All 8 are tests that change the page in a `TestRendered` handler.

## Epic 128 — every list (2026-12-22, release, `--jobs 6`)

Colour spaces (`docs/ROADMAP-epic128.md`). Every crashtest, testharness,
testdriver and reftest list run, no loss; the one that changed is copied
into `tests/wpt/baseline/`:

| List | Kind | Tests |
|---|---|---|
| `css_css-color` | reftest | 115 → 133 / 139 |

`a98rgb-001`, `prophoto-rgb-001`, `rec2020-001`, `display-p3-linear-*`
(6), the `*-l-over-*` lightness clamps (8), `color-mix-non-srgb-001`.

## Epic 127 — every list (2026-12-22, release, `--jobs 6`)

`var()` substitution (`docs/ROADMAP-epic127.md`). Every crashtest,
testharness, testdriver and reftest list run; the 7 that changed are copied
into `tests/wpt/baseline/`:

| List | Kind | Tests | Subtests |
|---|---|---|---|
| `css_css-variables` | reftest | 60 → 82 / 86 | – |
| `css_css-variables` | testharness | 12 → 13 / 16 | 47 → 51 |
| `css_css-variables-1_dev_basic` | testharness | 3 → 4 / 4 | 8 → 14 |
| `css_css-pseudo` | reftest | 77 → 79 / 96 | – |
| `css_css-values` | reftest | 56 → 57 / 69 | – |
| `css_css-images` | reftest | 82 → 73 / 99 | – |
| `css_css-transforms` | reftest | 331 → 330 / 362 | – |

The 11 lost passed only because the test and its reference both drew
nothing: each puts `var()` inside a function (`linear-gradient(… red
var(--from) …)`, `calc(25px * var(--scale))`), which was dropped. Drawn
now, they show two gaps that were there before:

- `gradient-longer-hue-{hsl,lch}-*` (10): the reference's `color-mix()` is
  kept as an 8-bit sRGB colour, so its lch midpoint is gamut-clipped
  (up to 105 / 255 off) and its hsl one rounded (1 / 255, no fuzz).
- `transform-3d-scales-different-x-y-dynamic-002`: `TestRendered` is never
  dispatched, so a change made in its handler is not drawn.

## Epic 126 — every list (2026-12-22, release, `--jobs 6`)

CSS tokenizer — non-ASCII names, url tokens, blocks
(`docs/ROADMAP-epic126.md`). Every crashtest, testharness, testdriver and
reftest list run, no loss; the 4 that changed are copied into
`tests/wpt/baseline/`:

| List | Kind | Tests | Subtests |
|---|---|---|---|
| `css_CSS2` | reftest | 2,742 → 2,766 / 2,936 | – |
| `css_css-syntax` | testharness | 7 → 9 / 11 | 52 → 55 |
| `css_css-values` | testharness | 21 / 32 | 942 → 946 |
| `html_basic` | testharness | 354 → 355 / 568 | 2,881 → 2,882 |

`css/CSS2/syntax/` encoding, `@charset`, url and block tests 22 → 45 / 48
(the `@charset` ones use non-ASCII class names); `html_basic` is
`id-attribute.html` (a non-ASCII id).

## Epic 125 — every list (2026-12-22, release, `--jobs 6`)

`-webkit-box` and line clamping (`docs/ROADMAP-epic125.md`). Every
crashtest, testharness, testdriver and reftest list run, no loss; the 2
that changed are copied into `tests/wpt/baseline/`:

| List | Kind | Tests | Subtests |
|---|---|---|---|
| `css_css-overflow` | reftest | 102 → 116 / 137 | – |
| `css_css-flexbox` | reftest | 479 → 480 / 517 | – |

`css/css-overflow/line-clamp/` 25 → 39 / 45; the flexbox one is
`webkit-box-vertical-writing-mode.html` (`-webkit-box` now parses).

## Epic 124 — every list (2026-12-22, release, `--jobs 6`)

Web Storage (`docs/ROADMAP-epic124.md`). Every crashtest, testharness,
testdriver and reftest list run, no loss; the 2 that changed are copied
into `tests/wpt/baseline/`:

| List | Kind | Tests | Subtests |
|---|---|---|---|
| `webstorage` | testharness | 4 → 34 / 34 | 32 → 89 |
| `html_iframe` | testharness | 37 → 39 / 102 | 400 → 404 |

## Epic 123 — every list (2026-12-22, release, `--jobs 6`)

DOM collections, traversal and node operations
(`docs/ROADMAP-epic123.md`). Every crashtest, testharness, testdriver and
reftest list run, no loss; the 4 that changed are copied into
`tests/wpt/baseline/`:

| List | Kind | Tests | Subtests |
|---|---|---|---|
| `dom_basic` | testharness | 117 → 143 / 179 | 1,400 → 1,469 |
| `html_basic` | testharness | 354 → 355 / 568 | 2,884 → 2,885 |
| `html_textfieldselection` | testharness | 10 / 11 | 723 → 740 |
| `pointerevents` | testdriver | 33 → 34 / 229 | 194 → 197 |

`dom/traversal/` all pass; `dom/nodes/getElementsByClassName-*` all but the
quirks-mode one.

## Epic 122 — every list (2026-12-22, release, `--jobs 6`)

Box property values (`docs/ROADMAP-epic122.md`). Every crashtest,
testharness, testdriver and reftest list run, no loss; the 6 that changed
are copied into `tests/wpt/baseline/`:

| List | Kind | Tests | Subtests |
|---|---|---|---|
| `css_css-logical` | testharness | 21 → 50 / 51 | 423 → 477 |
| `css_css-backgrounds` | testharness | 22 → 31 / 36 | 265 → 285 |
| `css_css-box` | testharness | 21 → 26 / 29 | 204 → 218 |
| `css_css-values` | testharness | 20 → 21 / 32 | 938 → 942 |
| `css_css-will-change` | reftest | 9 → 10 / 12 | – |
| `css_CSS2` | reftest | 2,741 → 2,742 / 2,936 | – |

## Epic 121 — every list (2026-12-21, release, `--jobs 6`)

Conditional rules and stylesheet syntax (`docs/ROADMAP-epic121.md`).
Every crashtest, testharness, testdriver and reftest list run, no loss;
the 6 that changed are copied into `tests/wpt/baseline/`:

| List | Kind | Tests | Subtests |
|---|---|---|---|
| `css_css-conditional` | reftest | 41 → 75 / 75 | – |
| `css_CSS2` | reftest | 2,727 → 2,741 / 2,936 | – |
| `css_css-variables` | reftest | 59 → 60 / 86 | – |
| `css_css-fonts` | reftest | 92 → 93 / 107 | – |
| `css_css-syntax` | testharness | 6 → 7 / 11 | 50 → 52 |
| `2dcontext` | testharness | 596 → 598 / 634 | 764 → 766 |

`CSS2/syntax/` 142 → 155 / 181 reftests.

## Epic 120 — every list (2026-12-21, release, `--jobs 6`)

Counters and generated content (`docs/ROADMAP-epic120.md`). Every
crashtest, testharness, testdriver and reftest list run, no loss; the 5
that changed are copied into `tests/wpt/baseline/`:

| List | Kind | Tests | Subtests |
|---|---|---|---|
| `css_CSS2` | reftest | 2,686 → 2,727 / 2,936 | – |
| `css_css-counter-styles` | reftest | 25 → 33 / 34 | – |
| `css_css-lists` | reftest | 31 → 36 / 43 | – |
| `css_css-contain` | reftest | 154 → 155 / 175 | – |
| `css_css-text` | reftest | 459 → 460 / 607 | – |

`CSS2/generated-content/` 131 → 163 / 165 reftests.

## Epic 119 — every list (2026-12-21, release, `--jobs 6`)

`aspect-ratio` (`docs/ROADMAP-epic119.md`). Every crashtest, testharness,
testdriver and reftest list run, no loss; the 5 that changed are copied
into `tests/wpt/baseline/`:

| List | Kind | Tests | Subtests |
|---|---|---|---|
| `css_css-sizing` | reftest | 182 → 265 / 288 | – |
| `css_css-sizing` | testharness | 21 → 23 / 30 | 87 → 96 |
| `css_css-flexbox` | reftest | 467 → 479 / 517 | – |
| `css_css-position` | testharness | 56 → 58 / 60 | 161 → 166 |
| `css_cssom` | testharness | 39 / 54 | 125 → 126 |

`css-sizing/aspect-ratio/` 127 → 206 / 213 reftests.

## Epic 118 — every list (2026-12-21, release, `--jobs 6`)

White space and line breaking (`docs/ROADMAP-epic118.md`). Every crashtest,
testharness, testdriver and reftest list run, no loss; the 4 that changed
are copied into `tests/wpt/baseline/`:

| List | Kind | Tests | Subtests |
|---|---|---|---|
| `css_css-text` | reftest | 338 → 459 / 607 | – |
| `css_css-text` | testharness | 81 → 97 / 122 | 812 → 846 |
| `css_css-ruby` | reftest | 28 → 29 / 37 | – |
| `dom_events` | testdriver | 51 → 52 / 98 | 69 → 70 |

In `css_css-text` reftest: `control-chars` 63 / 63, `break-spaces` 21 / 21,
`line-break-{loose,normal,strict}` 28 / 28, `line-break-anywhere` 29 / 30,
`word-break` 38 / 42, `pre-wrap` 33 / 37, `overflow-wrap` 14 / 19.

## Epic 117 — every list (2026-12-21, release, `--jobs 6`)

SVG DOM: the animated attributes and the SMIL timeline from script
(`docs/ROADMAP-epic117.md`). Every crashtest, testharness and reftest list
run, no loss; the 22 that changed are copied into `tests/wpt/baseline/`:

| List | Kind | Tests | Subtests |
|---|---|---|---|
| `svg_animations` | testharness | 1 → 182 / 273 | 5 → 192 |
| `svg_types` | testharness | 0 → 6 / 6 | 0 → 6 |
| `svg` | reftest | 93 → 95 / 177 | – |
| `selection` | testharness | 15 → 44 / 47 | 46 → 33,450 |
| `shadow_dom_basic` | testharness | 14 → 28 / 32 | 102 → 242 |
| `css_css-align` | testharness | 3 → 21 / 21 | 195 → 268 |
| `shadow-dom` | reftest | 17 → 20 / 20 | – |
| `dom_parsing_basic`, `html_allcollection`, `custom-elements` | testharness | 3 → 4 / 9, 0 / 2, 6 / 24 | 40 → 74, 1 → 40, 49 → 64 |
| `css_css-masking`, `css_css-transforms`, `css_css-logical`, `css_css-images` | testharness | 5 → 6 / 11, 10 → 11 / 15, 20 → 21 / 51, 0 → 1 / 3 | 37 → 87, 43 → 53, 411 → 423, 25 → 34 |
| `2dcontext`, `css_css-box`, `css_css-tables`, `css_css-color-adjust_dev_basic`, `html_iframe`, `encoding_api`, `webcrypto` | testharness | +1 or the same | +1 to +16 |
| `css_css-conditional` | reftest | 40 → 41 / 75 | – |

Most of the lists past the first three gain from the Boa fix of E117-M3 (a
function sees the `let` / `const` of a later script: the tests' helpers are
in one script and their data in the next). `svg/types/scripted/` (64 tests,
not a list) 0 → 49.

## Epic 116 — the lists it touched (2026-12-21, release, `--jobs 6`)

Widget appearance and css-ui left overs (`docs/ROADMAP-epic116.md`). 49
lists run, no loss but one subtest the binary before the epic fails too
(`minmax-length-computed.html` › `max(1mm, 2mm)`, an f32 rounding); the 13
that changed are copied into `tests/wpt/baseline/`:

| List | Kind | Tests |
|---|---|---|
| `css_css-ui` | reftest | 358 → 500 / 500 |
| `css_css-ui` | testharness | 25 → 32 / 32 |
| `html` | reftest | 380 → 383 / 471 |
| `css_css-cascade` | testharness | 7 → 9 / 9 |
| `css_css-animations` | testharness | 10 → 13 / 19 |
| `css_css-transitions` | testharness, reftest | 7 → 9 / 21, 2 → 3 / 3 |
| `css_css-text` | testharness | 68 → 81 / 122 |
| `css_css-color` | reftest | 113 → 115 / 139 |
| `css_css-values`, `css_css-backgrounds`, `css_css-text-decor`, `web-animations_api` | testharness | 12 → 20 / 32, 20 → 22 / 36, 3 → 5 / 6, 36 → 37 / 64 |

The last row's files were older than Epics 109–115 too; not all of it is
this epic's code.

## Epic 115 — the lists it touched (2026-12-21, release, `--jobs 6`)

`::first-letter`, `::first-line`, `quotes: auto` (`docs/ROADMAP-epic115.md`).
32 lists run, no loss; the 7 that changed are copied into
`tests/wpt/baseline/`:

| List | Kind | Tests | Subtests |
|---|---|---|---|
| `css_CSS2` | reftest | 2,261 → 2,686 / 2,936 | – |
| `css_css-content` | reftest | 6 → 22 / 23 | – |
| `css_css-pseudo` | reftest | 66 → 77 / 96 | – |
| `css_css-grid` | reftest | 161 → 163 / 222 | – |
| `css_css-flexbox` | testharness | 74 → 75 / 88 | 196 → 202 |
| `css_selectors`, `html` | reftest | 65 / 81, 380 / 471 | – |

`css_selectors` and `html` are the same tests as before (timings only). The
flexbox gain (`parsing/flex-invalid.html`, 6 subtests) is not this epic's
code; the file it replaces predates Epics 109–114 and was not traced further.

## Epic 114 — the lists it touched (2026-12-21, release, `--jobs 6`)

Form control state (`docs/ROADMAP-epic114.md`). 23 lists run and copied
into `tests/wpt/baseline/` (the others keep their Epic 108 files). Against
the files they replace (Epic 108; Epics 109–113 moved some of them too):

| List | Kind | Tests | Subtests |
|---|---|---|---|
| `html_basic` | testharness | 322 → 354 / 568 | 2,135 → 2,884 |
| `html_forms` | testdriver | 16 → 28 / 98 | 35 → 67 |
| `dom_basic` | testharness | 112 → 117 / 179 | 1,276 → 1,400 |
| `editing` | testdriver | 66 → 127 / 463 | 828 → 6,446 |
| `editing_basic` | testharness | 15 / 22 | 384 → 451 |
| `selection_api` | testharness | 3 → 4 / 22 | 52 → 112 |
| `html_textfieldselection` | testharness | 10 / 11 | 707 → 723 |

Unchanged: `html_interaction`, `html_interactive-elements`, `input-events`,
`uievents`, `accessibility`, `css_selectors` (testharness, testdriver,
reftest), `css_selectors-{3,4}_dev_basic`, `html_details`, reftest
`css_css-forms`, `html`, `html_semantics_forms_the-input-element`, crashtest
`html`, `html_semantics_forms_the-input-element`.

Epic 114 alone (measured at `d46a24609` and after M5), the form subtests of
`html_basic`, `html_forms` and `html_textfieldselection`: 934 / 1,244 →
1,084 / 1,260.

Passed before and fails now (accepted): `customizable-select/select-mouse-behavior.html`
› "fallbackbutton: / custombutton: Clicking the label should focus the
select button without opening the picker." The subtest before them used to
stop at `:checked`; it now clicks the select, whose native popup (E101-M5)
takes the next subtest's click. The customizable select is not modelled.

## Full run — after Epic 108 (2026-12-18)

Every list, release, `--jobs 3 --timeout 30`, the tree of E108-M6; it is the
committed `tests/wpt/baseline/`. The lists E108-M6 touched last were run again
with its final tree.

| Kind | Tests | Rate | Subtests |
|------|------:|-----:|---------:|
| testharness | 2,758 / 4,529 | 60.9 % | 28,412 / 38,380 |
| reftest | 6,878 / 8,967 | 76.7 % | – |
| crashtest | 1,435 / 1,436 | 99.9 % | – |
| **all** | **11,071 / 14,932** | **74.1 %** | |
| testdriver | 319 / 1,324 | 24.1 % | 2,936 / 13,061 |

After Epic 105: 59.0 % (8,810 tests), testdriver 230; 37,225 testharness
subtests ran then, 38,380 now.

Passed after Epic 105 and not now (128 tests, 305 subtests; the reasons are in
`docs/design/E108-M6.md`, "Left as they are"):

- 43 `parsing/*-invalid` tests and most of the subtests (260): `el.style`
  keeps values of properties the engine does not model or the probe cannot
  judge (M3) — animations, transitions, logical properties, `color-scheme`,
  `mask-composite`, `minmax()` of times and angles. They need a value grammar
  per property.
- Ruby and empty lines: `contain-paint-005`, `-006`, `-008`,
  `contain-paint-ignored-cases-ruby-containing-block-001`,
  `ruby-dynamic-removal-003` (an empty ruby line has a height).
- Passed by chance before, both sides as wrong: the nine
  `canvas.2d.fontStretch.*` of `OffscreenCanvas`, `contain-size-flexbox-002`
  (overlay scrollbars), `text-underline-position-auto-001` (vertical text),
  `position-sticky-on-minimum-scale` (viewport scale), the seven
  `svg-filter-render-*` frames, the four customizable `<select>` tests.
- Layout from M7 not yet matched: `abspos-width-001`,
  `synthesized-baseline-table-cell-001`, `flexbox-baseline-multi-line-vert-001`,
  `overflow-area-003`, `content-visibility-fieldset-size`,
  `shape-outside-formatting-context`, `caption-cyclic-percentage`, the
  `grid-lanes` and subgrid tests (`repeat(auto-fill)`, implicit placement,
  a larger gap), `overflow-clip-margin-mul-column-*`, the eight
  `line-break-loose-*`, four `text-spacing-trim-feature-001`,
  `text-align-justify-tabs-001`, `text-overflow-ellipsis-self-painting` and
  `-width-001` (the ellipsis changes the inline box).
- Paint: `gradient-*-hue-lch` (no `lch` interpolation), `image-orientation-mask-image`,
  `custom-highlight-painting-text-decoration-001`,
  `scale-transform-filtered-text`, `filter-scaling-001`,
  `backdrop-filter-edge-clipping`, `backdrop-filter-reference-filter`,
  `image-loading-subpixel-clip`, `rect-sizing-viewport-units.svg`,
  `offset-distance-interpolation-001`, `replaced-element-028`.
- Scripts and input: `compile-error-in-body-onerror` (a `<body on…>` after a
  script set the handler), `inert-node-is-not-highlighted`,
  `smooth-scrollIntoView-with-unrelated-gesture-scroll`,
  `scroll-marker-hover-remove`, three `pointerevents` tests,
  `data_transfer_on_input_event_with_insertfrompaste_type`,
  `spaces-at-end-of-path-data`, `derive_key_and_encrypt` (WebCrypto, Epic
  106), `send-data-es-object`.

## Full run — after Epic 105 (2026-12-17)

Every list, release, `--jobs 3 --timeout 30`; it was the committed
`tests/wpt/baseline/` until Epic 108. The run took the tree of `114adb281`; the `html_*`,
`dom_*`, `css_cssom*` and `css_css-text` lists were run again with E108-M1.

| Kind | Tests | Rate | Subtests |
|------|------:|-----:|---------:|
| testharness | 2,325 / 4,529 | 51.3 % | 25,973 / 37,225 |
| reftest | 5,050 / 8,967 | 56.3 % | – |
| crashtest | 1,435 / 1,436 | 99.9 % | – |
| **all** | **8,810 / 14,932** | **59.0 %** | |
| testdriver (new, E105-M4) | 230 / 1,324 | 17.4 % | 2,590 / 13,002 |

testdriver is not in "all", so the rate compares with earlier runs (57.8 %
after Epic 104). Four tests that need testdriver left the testharness list
`selection`.

Passed after Epic 104 and not now, all for E108 (`docs/ROADMAP-epic108.md`):

- `overflow-abpos-transform.html`, `visibility-collapse-row-005.html`,
  `scrollWidthHeight-overflow-visible-margin-collapsing.html`: the scroll
  extent leaves out transforms, collapsed rows and inline flex boxes (M4).
- `css-grid/subgrid/abs-pos-001.html`: needs `grid-auto-columns` (M4).
- `document-color-02.html`, `-04.html`, one subtest each: compared
  `document.fgColor` with `body.text` while both were `undefined` (M2).

## Epic 103 — milestone runs only (2026-12-11)

Epic 103 changes frame times, not results: no list was rerun at E103-M6 and
`tests/wpt/baseline/` is unchanged. The milestones reran these lists on
their own trees (debug, `--jobs 3`) and found no per-test change:
`css_css-display` 69/93, `css_css-tables` 39/82, `css_CSS2` 1601/2936 (M3,
M4), `css_css-backgrounds` 130/321, `css_css-transforms` 193/362,
`css_filter-effects` 83/131 (M5), `css_selectors` 1/1, `css_cssom` 18/54,
`dom_basic` 85/179, `html_basic` 218/568 (M2). The WPT runner renders each
page from scratch, so these cover the refactored full path only.

## Epic 101 — milestone runs only (2026-12-11)

As for Epics 100 and 99, no list was rerun at E101-M6 and
`tests/wpt/baseline/` is unchanged; the new lists `selection_api`,
`editing_basic` and `clipboard_apis` have no baseline. Measured by the
milestones (debug build, `--jobs 3`); "before" is the tree without the
milestone:

| List | Before | After | Measured at |
|------|--------|-------|-------------|
| th `html_textfieldselection` (the 5 listed before) | 0 / 5 (3 / 54) | 3 / 5 (101 / 103) | M3 |
| th `html_textfieldselection` (11: six `auto-fail` lines enabled) | — | 9 / 11 (723 / 725) | M3 |
| th `selection` | 0 / 51 (0 / 60) | 11 / 51 (38 / 64) | M2 |
| th `selection_api` (new) | 0 / 22 (0 / 94) | 2 / 22 (50 / 111) | M2 |
| th `editing_basic` (new) | 0 / 22 (11 / 122) | 5 / 22 (74 / 130) | M4, without M2's `getSelection` |
| th `clipboard_apis` (new) | 1 / 1 (9 / 9) | same | M3 |
| th `dom_basic` | 83 / 179 (1,237 / 1,541) | 85 / 179 (1,243 / 1,545) | M2 |
| th `html_basic` | 216 / 568 | same | M3, M4, M5 |

No regression was reported. 28 `selection` tests end in a harness error:
`selection/common.js` calls `document.createProcessingInstruction`, which
is missing. `editing_basic` was measured before `getSelection` existed and
should be higher on `main`.

## Epic 99 — milestone runs only (2026-12-11)

As for Epic 100, no list was rerun at E99-M6 and `tests/wpt/baseline/` is
unchanged; the new lists `html_iframe` and `webmessaging_channel` have no
baseline. Measured by the milestones (release, `--jobs 3`); "before" is the
tree without the milestone:

| List | Before | After | Measured at |
|------|--------|-------|-------------|
| th `html_postmessage` | 0 / 32 (0 / 34) | 27 / 32 (63 / 68) | M4 (15 / 32), then M3 + sender wiring, measured by M5 |
| th `webmessaging_channel` (new) | 1 / 95 (9 / 136) | 83 / 95 (126 / 143) | M4 (54 / 95), M5 |
| th `html_iframe` (new) | 12 / 102 (106 / 441) | 32 / 102 (199 / 564) | M3, M5 |
| th `html_basic` | 196 / 568 (1,822 / 3,108) | 216 / 568 (1,870 / 3,203) | M3, M5 |
| th `dom_basic` | 80 / 179 | 83 / 179 | M3 |
| th `worker` | 82 / 128 | 99 / 128 | M4 |
| ref `css_css-color-adjust` | 1 / 13 | 9 / 13 | M2 |
| ref `css_css-position` | 32 / 108 | 34 / 108 | M2 |
| ref `html` | 358 / 471 | 357 / 471 | M2 |
| th `x-frame-options`, `frame-ancestors` | 0 / 5, 0 / 11 | same at M2; not remeasured after M3 | M2 |

Passed before, fails now — accepted for the same reason as Epic 100's
(test and reference were the same placeholder box):
`html/rendering/non-replaced-elements/the-page/body-margin-{1a,1c,1e,2a,2c,2e}`
(M2) — the frames now render, and `<body marginwidth>` / `marginheight`
presentational hints are missing in the style crate.

## Epic 100 — milestone runs only (2026-12-10)

No list was rerun at E100-M6 (skipped by decision: the machine was at load
80 and two full runs had been stopped for low memory), so
`tests/wpt/baseline/` is unchanged: testharness from Epic 102, reftest /
crashtest from Epic 98, and the three new lists (`web-animations_api`,
`svg_animations` ×2) have no baseline yet. What each milestone measured on
its own branch (release, `--jobs 3`), before → after:

| List | Before | After | Milestone |
|------|--------|-------|-----------|
| th `2dcontext` | 36 / 634 (61 / 815) | 589 / 634 (757 / 815) | M5 |
| ref `html` | 355 / 471 | 358 / 471 | M5 |
| th `web-animations_api` (new) | 0 / 64 (61 / 1,194) | 36 / 64 (1,024 / 1,201) | M4 |
| ref `css_filter-effects` | 81 / 131 | 82 / 131 | M2 |
| ref `css_css-backgrounds` | 123 / 321 | 130 / 321 | M2 (zero-size `fill_rect` fix) |
| ref `svg_animations` (new) | – | 4 / 16 | M3 |
| th `svg_animations` (new) | – | 2 / 273 (3 / 302) | M3 |
| th `css_css-animations`, `css_css-transitions`, `web-animations` | 8 / 19, 4 / 21, 1 / 1 | same | M4 |

Passed before, fails now — accepted (each passed only because the test and
its reference were equally empty):

- `css/filter-effects/filter-region-transformed-child-001` (M2): the filter
  region is right, its edge pixels are anti-aliased differently.
- `css/filter-effects/feImage-orientation.tentative` (M2): ~2,000 pixels
  off by up to 21 (fuzzy allows 5 / 1,115) — the JPEG decoder's chroma
  upsampling is not symmetric under the EXIF rotation.
- `html/canvas/…/canvas_shadows_system_colors` (M5): the canvas now draws
  its drop shadow; the reference's `background-color: GrayText` (a system
  colour) is not painted.

Not measured: the four milestones together on `main`.

## Epic 102 — testharness only (2026-12-10, release, `--jobs 4 --timeout 30`)

The E102-M6 rerun finished every testharness list; reftest and crashtest
were stopped by low memory (16 / 91 reftest lists) and then skipped by
decision, so `tests/wpt/baseline/testharness/` is the E102 run and
`reftest/` / `crashtest/` stay the E98 run below.

| Kind | Tests passing | Rate | Subtests passing | After Epic 98 |
|------|---------------|------|------------------|---------------|
| testharness | 1,323 / 3,948 | 33.5 % | 22,169 / 33,701 | 924 (23.7 %), 20,012 / 27,556 |
| all (reftest / crashtest from E98) | 7,423 / 14,335 | 51.8 % | | 7,024 (49.2 %) |

Testharness outcomes: 2,134 fail, 426 timeout, 65 error (was 213: WPT mode
now trusts `wpt serve`'s test CA, `STARFISH_WPT_CA`, so `https` tests
load). New list `eventsource` (46 tests).

| List | After Epic 98 | After Epic 102 |
|------|---------------|----------------|
| `websocket` | 0 / 261 | 197 / 261 |
| `worker` | 0 / 128 | 83 / 128 |
| `eventsource` (new) | – | 41 / 46 |
| `csp` | 29 / 76 | 44 / 76 |
| `cookies` | 1 / 4 | 4 / 4 |
| `cors` | 9 / 13 | 10 / 13 |
| `fetch_basic` | 22 / 61 | 44 / 61 (`.any.worker.html` variants run) |
| `xhr_basic` | 86 / 141 | 106 / 141 |
| `html_basic` | 176 / 568 | 179 / 568 |

Passed before, fails now: one `referrer-policy` subtest (`same-origin/xhr`,
keep-origin redirect — the server-dropped redirect of the E98 list). The
run first showed ~190 lost `*-invalid.html` subtests: E98's relaxation of
`el.style` validation let invalid values through (the E98 rerun of
testharness lists was partial and missed it); E102-M6 narrowed it
(`fa3feb2`). Remaining websocket failures are mostly `?wss` variants and
handler order (`onopen` after `addEventListener` listeners); worker ones
need `MessageChannel`, `SharedWorker`, iframes, `OffscreenCanvas`.

## Baseline — 2026-12-10, after Epic 98 (release, `--jobs 4–6 --timeout 30`)

| Kind | Tests passing | Rate | Subtests passing | After Epic 107 |
|------|---------------|------|------------------|----------------|
| testharness | 924 / 3,902 | 23.7 % | 20,012 / 27,556 | 798 (20.6 %), 6,820 / 15,700 |
| reftest | 4,684 / 8,951 | 52.3 % | – | 4,668 (52.2 %) |
| crashtest | 1,416 / 1,436 | 98.6 % | – | 1,417 (98.7 %) |
| **all** | **7,024 / 14,289** | **49.2 %** | | 6,883 (48.2 %) |

Outcomes: testharness 2,224 fail, 541 timeout, 213 error; reftest 4,241
fail, 25 error, 1 timeout; crashtest 19 error (all `https`), 1 timeout.
**No engine panics.** E98-M3 added the list `encoding_api` (23 tests,
11,847 subtests — most of the subtest growth).

Largest testharness gaps now (failing subtests): `html_basic` (1,293),
`2dcontext` (751), `websocket` (642), `css_css-logical` (338), `dom_basic`
(310), `css_css-values` (285), `css_css-backgrounds` (221),
`shadow_dom_basic` (166), `x-frame-options` (147), `css_css-align` (145).

### Epic 98: what moved, and what passed before and fails now

125 tests went from failing to passing: `xhr_basic` 20 → 86 / 141,
`fetch_basic` 0 → 22 / 61, `cors` 1 → 9 / 13, `fileAPI` 0 → 3 / 6,
`dom_abort` 0 → 1 / 5, `encoding_api` 18 / 23 (new), and a few `CSS2` /
`html` reftests that use legacy encodings or `fetch`.

Passing before, failing now:

- **`referrer-policy` (16 subtests, list 2 / 17 either way)**: before E98
  `fetch` sent no `Referer`, so every "Expects omitted" passed by accident.
  Now requests carry one and follow `<meta name=referrer>`; still wrong:
  cross-origin `strict-origin-when-cross-origin` sends the full URL for the
  redirect variants, same-origin redirects are dropped by the WPT server
  ("Peer disconnected"), and a meta removed or added after parsing is
  ignored (`meta-referrer-removed-1`, `meta-referrer-outofhead-fetch`).
- **CSS `*-valid.html` parsing (3 subtests)**: `letter-spacing` percentages
  (`120%`, `-10%`) — the E107 `el.style` validity probe; E98 made it keep
  valid values it can't apply (`fit-content`, `inline-end`, `calc()`,
  strings, `wrap-reverse`).
- `dom/abort/event.any.html` (1 subtest): the abort event isn't trusted.
- `content-security-policy/script-src/scriptnonce-redirect.sub.html`:
  timeout (a redirected script).
- `css-text/letter-spacing/letter-spacing-trim-start-002` (1 subtest).
- `css-grid/parsing/grid-template-columns-crash.html` (crashtest): timeout
  under load — 36–45 s with the E107 binary too (100,000 `repeat()`s), not
  an E98 change.

### Epic 107: what moved, and what passed before and fails now (E107 baseline: 798 / 6,820 / 4,668 / 1,417, 48.2 %)

950 tests went from failing to passing and 138 the other way (before the
`el.style` validity fix of E107-M7; after it, 122). The ones that fail now
were almost all passing by accident:

- **CSS2 / css-text `.xht` reftests (≈ 67)**: as HTML, a `<style>` wrapped in
  `<![CDATA[`, a `&gt;` in a selector, or `<html>` attributes were lost in
  the test *and* its reference alike; the XML parser (E107-M3) keeps them,
  which exposes real layout gaps (abspos static position, `inline-table`
  shrink-to-fit, root-element abspos and canvas background, `line-break`).
- **Pages with `<br>` (≈ 28)**: `<br>` never broke a line before E107-M7, so
  a test and a reference that both relied on it matched; now one side
  differs where layout is still wrong.
- **CSS `*-invalid.html` parsing tests (126 subtests)**: before E107-M6, `el.style['max-height'] = …`
  was a plain expando, so every "should not set the property value"
  subtest passed. `el.style` now stores values, validated by
  `starfish_style::declaration_valid`; the cascade still accepts some invalid
  values (negative `max-height` / `line-height` / `border-width`,
  `text-shadow` with four lengths, `transform-origin: right left`, extra
  `overflow` / `gap` values, `max(1%, 0)` in a length, `box-shadow` with two
  `inset`s, gradient `at` positions).
- **Other reftests (28)**, not triaged: `css-text/hyphens-span-001/002`,
  `text-autospace-*` (3), `white-space-applies-to-text-001`,
  `white-space-pre-wrap-justify-002`, `text-wrap-balance-align-001`,
  `css-ui/transparent-accent-color-001/002`, `text-overflow-ellipsis-indent-001`,
  `css-align/abspos/{align,justify}-self-stretch-auto-margins-aspect-ratio`,
  `css-position/position-{absolute,fixed}-root-element-flex`,
  `css-logical/logical-values-float-clear-reftest`, `css-images/gradient-eval-001`,
  `css-masking/clip-path-ellipse-006`, `css-pseudo/first-letter-opacity-float-001`,
  `marker-variable`, `css-overflow/*-scroll-into-view` (2),
  `cssom-view/scrollingElement-quirks-dynamic-001`,
  `css-values/viewport-units-scrollbars-dynamic-001`,
  `css-contain/content-visibility-with-top-layer-003`,
  `css-tables/col-change-span-bg-invalidation-001`,
  `css-position/overlay-transition-backdrop-entry`,
  `CSS2/normal-flow/block-in-inline-first-line-002`,
  `html/canvas` `2d.composite.full.mode.alpha`, `text/direction-rtl`.
- **testharness**: `html/semantics/.../execution-timing/112.html` (the window
  now gets `DOMContentLoaded`, which shows that async scripts run before it);
  `css-syntax/unclosed-url-at-eof` (2 subtests).

### First baseline — after Epic 97 (`ea76d1f`, release, `--jobs 6 --timeout 30`)

| Kind | Tests passing | Rate | Subtests passing |
|------|---------------|------|------------------|
| testharness | 543 / 3,879 | 14.0 % | 3,675 / 14,080 |
| reftest | 4,095 / 8,951 | 45.7 % | – |
| crashtest | 1,416 / 1,436 | 98.6 % | – |
| **all** | **6,054 / 14,266** | **42.4 %** | |

Outcomes: testharness 2,404 fail, 716 timeout, 216 error; reftest 4,818
fail, 12 crash, 25 error, 1 timeout; crashtest 1 crash, 19 error.

What the numbers mostly are:

- **Errors on `https` URLs** (all 19 crashtest errors, many others): HTTPS
  test URLs need trust for the WPT certificate — a non-goal of Epic 97.
- **testharness timeouts** (716), by top directory: `html` (197), workers
  (166, Epic 102), `css` (148), `dom` (34), WebSocket (31, Epic 102). Not yet
  triaged; many `html` ones open iframes or navigate (Epic 99).
- **Engine panics** (13): crashtest `css/CSS2/linebox/crashtests/dir-change-simplifed-crash.html`;
  reftests `css-contain/contain-paint-clip-003/004`, `css-flexbox/layout-algorithm_algo-cross-line-002`,
  `overflow-area-002`, `percentage-heights-004`, `percentage-size-subitems-001`,
  `css-text/white-space/trailing-space-rtl-001`, `cssom-view/scrollTop-display-change`,
  `css-grid/grid-model/grid-container-scrollbars-sizing-001`,
  `css-grid/subgrid/scrollbar-gutter-001/002`, `CSS2/text/text-align-white-space-005.xht`.
- **CSS2 reftests** (1,067 / 2,936): 2,734 of them are `.xht` files, which
  are parsed as HTML (no XML parser) — 962 pass; the 201 `.html` ones pass
  104.
- **Largest testharness gaps** (failing subtests): `html_basic` (1,370),
  `dom_basic` (1,038), `css_css-color-4_dev_basic` (850), `websocket` (640),
  `2dcontext` (626), `fetch_basic` (463), `css_css-values` (433),
  `css_css-logical` (354), `xhr_basic` (327), `css_css-align` (242).

## Order of the next epics (E97-M7 decision; Epics 107, 98, 102, 100 and 99 done)

Rule (plan): lowest pass rate × highest real-site impact first.

1. **Epic 107 — core web-compat gaps** (new; the `E107` rows of
   `docs/PARITY.md`, formerly unassigned): the 13 engine panics, XML / XHTML
   parsing, DOM interface objects and event constructors (`CustomEvent`,
   `Comment`, `DOMException`, `Range` gaps, `createEvent`, `createElementNS`),
   CSSOM and color serialization (`css-color-4`), CSS units (`pt`, `ch`, …),
   `@import`, space-separated `rgb()`, missing properties (`order`,
   `flex-flow`, `inset`, …), media features. These are most of the failing
   `dom_basic` / `html_basic` / `css_*` subtests and break real pages
   (frameworks, print-unit stylesheets, Tailwind colours).
2. **Epic 98** — encoding, binary data, Fetch (`fetch_basic` 0/61,
   `xhr_basic` 20/141, `cors` 1/13).
3. **Epic 102** — network and workers (`websocket` 0/261, `worker` 0/128).
4. **Epic 100** — graphics (`2dcontext` 36/634, `svg` reftests 72/177).
5. **Epic 99** — iframes (most `html` timeouts).
6. **Epic 101** — selection, clipboard, editing.

Epics 103–106 (performance, memory, embedding, storage) keep their plan
order after these; they do not depend on the order above.

## Per list (after Epic 98)

| Area | Kind | Pass | Rate | Subtests |
|---|---|---|---|---|
| 2dcontext | testharness | 36/634 | 5.7% | 61/812 |
| cookies | testharness | 1/4 | 25.0% | 2/3 |
| cors | testharness | 9/13 | 69.2% | 210/226 |
| csp | testharness | 29/76 | 38.2% | 34/96 |
| css_compositing | testharness | 1/3 | 33.3% | 3/35 |
| css_css-align | testharness | 6/21 | 28.6% | 123/268 |
| css_css-animations | testharness | 8/19 | 42.1% | 33/63 |
| css_css-backgrounds | testharness | 9/36 | 25.0% | 85/306 |
| css_css-backgrounds-3_dev_basic | testharness | 0/3 | 0.0% | 2/17 |
| css_css-box | testharness | 16/29 | 55.2% | 146/223 |
| css_css-cascade | testharness | 3/9 | 33.3% | 14/27 |
| css_css-color-3_dev_basic | testharness | 0/1 | 0.0% | 0/1 |
| css_css-color-4_dev_basic | testharness | 19/24 | 79.2% | 868/874 |
| css_css-color-adjust_dev_basic | testharness | 1/1 | 100.0% | 16/16 |
| css_css-display | testharness | 8/13 | 61.5% | 16/25 |
| css_css-flexbox | testharness | 35/88 | 39.8% | 110/229 |
| css_css-flexbox-1_dev_basic | testharness | 5/71 | 7.0% | 5/71 |
| css_css-font-loading | testharness | 0/2 | 0.0% | 0/2 |
| css_css-fonts | testharness | 4/10 | 40.0% | 36/45 |
| css_css-grid | testharness | 5/53 | 9.4% | 37/105 |
| css_css-images | testharness | 0/3 | 0.0% | 14/45 |
| css_css-inline | testharness | 2/3 | 66.7% | 14/17 |
| css_css-lists | testharness | 4/12 | 33.3% | 6/19 |
| css_css-logical | testharness | 14/51 | 27.5% | 139/477 |
| css_css-masking | testharness | 5/11 | 45.5% | 83/122 |
| css_css-nesting | testharness | 5/6 | 83.3% | 7/8 |
| css_css-overflow | testharness | 8/24 | 33.3% | 31/66 |
| css_css-position | testharness | 25/60 | 41.7% | 69/169 |
| css_css-pseudo | testharness | 2/2 | 100.0% | 2/2 |
| css_css-sizing | testharness | 11/30 | 36.7% | 58/114 |
| css_css-syntax | testharness | 3/11 | 27.3% | 39/57 |
| css_css-tables | testharness | 16/32 | 50.0% | 31/72 |
| css_css-text | testharness | 44/122 | 36.1% | 246/367 |
| css_css-text-decor | testharness | 2/6 | 33.3% | 17/33 |
| css_css-transforms | testharness | 1/15 | 6.7% | 7/72 |
| css_css-transforms-1_dev_basic | testharness | 0/3 | 0.0% | 0/3 |
| css_css-transitions | testharness | 4/21 | 19.0% | 12/86 |
| css_css-ui | testharness | 18/32 | 56.2% | 41/101 |
| css_css-values | testharness | 12/32 | 37.5% | 567/852 |
| css_css-variables | testharness | 6/16 | 37.5% | 27/56 |
| css_css-variables-1_dev_basic | testharness | 2/4 | 50.0% | 5/14 |
| css_css-will-change | testharness | 0/2 | 0.0% | 0/3 |
| css_css-writing-modes | testharness | 2/6 | 33.3% | 9/15 |
| css_css21_dev_basic | testharness | 20/37 | 54.1% | 20/49 |
| css_cssom | testharness | 17/54 | 31.5% | 81/153 |
| css_cssom-view | testharness | 11/41 | 26.8% | 206/296 |
| css_cssom-view-1_dev_basic | testharness | 7/16 | 43.8% | 89/104 |
| css_cssom_basic | testharness | 0/3 | 0.0% | 0/4 |
| css_cssom_view | testharness | 1/2 | 50.0% | 5/12 |
| css_filter-effects | testharness | 0/1 | 0.0% | 0/1 |
| css_selectors | testharness | 1/1 | 100.0% | 1/1 |
| css_selectors-3_dev_basic | testharness | 38/42 | 90.5% | 38/42 |
| css_selectors-4_dev_basic | testharness | 21/27 | 77.8% | 85/107 |
| css_shadow_basic | testharness | 14/22 | 63.6% | 15/29 |
| custom-elements | testharness | 5/24 | 20.8% | 34/129 |
| dom_abort | testharness | 1/5 | 20.0% | 17/19 |
| dom_basic | testharness | 77/179 | 43.0% | 1214/1524 |
| dom_parsing_basic | testharness | 3/9 | 33.3% | 40/100 |
| encoding_api | testharness | 18/23 | 78.3% | 11749/11847 |
| fetch_basic | testharness | 22/61 | 36.1% | 482/561 |
| fileAPI | testharness | 3/6 | 50.0% | 10/11 |
| frame-ancestors | testharness | 0/11 | 0.0% | 0/12 |
| fullscreen | testharness | 0/5 | 0.0% | 0/8 |
| geolocation | testharness | 0/1 | 0.0% | 0/4 |
| html_allcollection | testharness | 0/2 | 0.0% | 1/43 |
| html_basic | testharness | 176/568 | 31.0% | 1423/2719 |
| html_details | testharness | 0/8 | 0.0% | 45/74 |
| html_media_muted | testharness | 0/1 | 0.0% | 0/16 |
| html_postmessage | testharness | 0/32 | 0.0% | 0/34 |
| html_textfieldselection | testharness | 0/5 | 0.0% | 3/54 |
| html_unhandled_promise_rejections | testharness | 0/2 | 0.0% | 0/2 |
| indexeddb | testharness | 0/3 | 0.0% | 0/2 |
| intersection-observer | testharness | 0/8 | 0.0% | 7/22 |
| media_source | testharness | 1/7 | 14.3% | 1/27 |
| mediacapture-fromelement | testharness | 0/2 | 0.0% | 0/2 |
| mediacapture-streams | testharness | 0/4 | 0.0% | – |
| mixed-content | testharness | 0/7 | 0.0% | – |
| page_visibility_basic | testharness | 0/3 | 0.0% | 1/13 |
| permissions | testharness | 0/1 | 0.0% | 0/1 |
| referrer-policy | testharness | 2/17 | 11.8% | 27/143 |
| selection | testharness | 0/51 | 0.0% | 0/60 |
| shadow_dom_basic | testharness | 8/32 | 25.0% | 50/216 |
| streams | testharness | 0/13 | 0.0% | 0/39 |
| svg_types | testharness | 0/6 | 0.0% | 0/6 |
| touch_events | testharness | 1/1 | 100.0% | 16/16 |
| uievents_wheel | testharness | 1/1 | 100.0% | 2/2 |
| url | testharness | 3/11 | 27.3% | 23/30 |
| web-animations | testharness | 1/1 | 100.0% | 3/3 |
| webaudio_analysernode | testharness | 0/11 | 0.0% | 20/52 |
| webaudio_audiobuffer | testharness | 0/5 | 0.0% | 17/46 |
| webaudio_audiobuffersourcenode | testharness | 0/25 | 0.0% | 48/102 |
| webaudio_audiocontext | testharness | 0/17 | 0.0% | 19/76 |
| webaudio_audionode | testharness | 0/10 | 0.0% | 25/51 |
| webaudio_audioparam | testharness | 0/46 | 0.0% | 124/259 |
| webaudio_audioworklet | testharness | 0/37 | 0.0% | – |
| webaudio_biquadfilternode | testharness | 0/16 | 0.0% | 71/106 |
| webaudio_channelmerger | testharness | 0/6 | 0.0% | 6/20 |
| webaudio_channelsplitter | testharness | 0/2 | 0.0% | 1/7 |
| webaudio_constantsourcenode | testharness | 0/5 | 0.0% | 20/37 |
| webaudio_convolvernode | testharness | 0/14 | 0.0% | 60/106 |
| webaudio_delaynode | testharness | 0/11 | 0.0% | 47/68 |
| webaudio_destinationnode | testharness | 0/1 | 0.0% | 0/1 |
| webaudio_dynamicscompressornode | testharness | 0/2 | 0.0% | 4/5 |
| webaudio_gainnode | testharness | 0/4 | 0.0% | 4/9 |
| webaudio_iirfilternode | testharness | 0/5 | 0.0% | 32/70 |
| webaudio_mediaelementaudiosourcenode | testharness | 0/3 | 0.0% | 0/1 |
| webaudio_mediastream | testharness | 0/4 | 0.0% | 0/6 |
| webaudio_offlineaudiocontext | testharness | 0/6 | 0.0% | 11/47 |
| webaudio_oscillatornode | testharness | 0/4 | 0.0% | 26/44 |
| webaudio_pannernode | testharness | 0/16 | 0.0% | 74/126 |
| webaudio_periodicwave | testharness | 0/2 | 0.0% | – |
| webaudio_processing_model | testharness | 0/3 | 0.0% | 0/3 |
| webaudio_root | testharness | 0/1 | 0.0% | 3/7 |
| webaudio_scriptprocessornode | testharness | 0/2 | 0.0% | 0/1 |
| webaudio_stereopanner | testharness | 0/4 | 0.0% | 30/47 |
| webaudio_waveshapernode | testharness | 0/7 | 0.0% | 17/40 |
| webcrypto | testharness | 0/93 | 0.0% | 27/39 |
| webrtc | testharness | 1/1 | 100.0% | 1/1 |
| websocket | testharness | 0/261 | 0.0% | 0/642 |
| webstorage | testharness | 4/34 | 11.8% | 30/75 |
| worker | testharness | 0/128 | 0.0% | 2/136 |
| x-frame-options | testharness | 0/5 | 0.0% | 0/147 |
| xhr_basic | testharness | 86/141 | 61.0% | 380/428 |
| FileAPI | reftest | 1/1 | 100.0% | – |
| content-security-policy | reftest | 1/1 | 100.0% | – |
| css_CSS2 | reftest | 1349/2936 | 45.9% | – |
| css_compositing | reftest | 10/21 | 47.6% | – |
| css_css-align | reftest | 4/14 | 28.6% | – |
| css_css-anchor-position | reftest | 6/8 | 75.0% | – |
| css_css-animations | reftest | 2/6 | 33.3% | – |
| css_css-backgrounds | reftest | 123/321 | 38.3% | – |
| css_css-borders | reftest | 14/23 | 60.9% | – |
| css_css-box | reftest | 0/2 | 0.0% | – |
| css_css-break | reftest | 12/34 | 35.3% | – |
| css_css-cascade | reftest | 7/11 | 63.6% | – |
| css_css-color | reftest | 78/139 | 56.1% | – |
| css_css-color-adjust | reftest | 1/13 | 7.7% | – |
| css_css-conditional | reftest | 36/75 | 48.0% | – |
| css_css-contain | reftest | 131/175 | 74.9% | – |
| css_css-content | reftest | 5/23 | 21.7% | – |
| css_css-counter-styles | reftest | 10/34 | 29.4% | – |
| css_css-display | reftest | 69/93 | 74.2% | – |
| css_css-flexbox | reftest | 276/517 | 53.4% | – |
| css_css-font-loading | reftest | 2/2 | 100.0% | – |
| css_css-fonts | reftest | 79/107 | 73.8% | – |
| css_css-forms | reftest | 1/2 | 50.0% | – |
| css_css-gaps | reftest | 9/16 | 56.2% | – |
| css_css-grid | reftest | 123/222 | 55.4% | – |
| css_css-highlight-api | reftest | 4/12 | 33.3% | – |
| css_css-image-animation | reftest | 2/4 | 50.0% | – |
| css_css-images | reftest | 69/99 | 69.7% | – |
| css_css-inline | reftest | 35/51 | 68.6% | – |
| css_css-layout-api | reftest | 0/8 | 0.0% | – |
| css_css-lists | reftest | 26/43 | 60.5% | – |
| css_css-logical | reftest | 0/5 | 0.0% | – |
| css_css-masking | reftest | 62/174 | 35.6% | – |
| css_css-multicol | reftest | 56/79 | 70.9% | – |
| css_css-namespaces | reftest | 3/8 | 37.5% | – |
| css_css-nesting | reftest | 3/7 | 42.9% | – |
| css_css-overflow | reftest | 79/137 | 57.7% | – |
| css_css-paint-api | reftest | 0/4 | 0.0% | – |
| css_css-position | reftest | 32/108 | 29.6% | – |
| css_css-properties-values-api | reftest | 1/1 | 100.0% | – |
| css_css-pseudo | reftest | 63/96 | 65.6% | – |
| css_css-rhythm | reftest | 1/1 | 100.0% | – |
| css_css-ruby | reftest | 27/37 | 73.0% | – |
| css_css-scroll-snap | reftest | 1/1 | 100.0% | – |
| css_css-scrollbars | reftest | 9/12 | 75.0% | – |
| css_css-shadow | reftest | 23/48 | 47.9% | – |
| css_css-shapes | reftest | 6/13 | 46.2% | – |
| css_css-sizing | reftest | 86/288 | 29.9% | – |
| css_css-syntax | reftest | 1/1 | 100.0% | – |
| css_css-tables | reftest | 39/82 | 47.6% | – |
| css_css-text | reftest | 247/607 | 40.7% | – |
| css_css-text-decor | reftest | 57/78 | 73.1% | – |
| css_css-transforms | reftest | 189/362 | 52.2% | – |
| css_css-transitions | reftest | 2/3 | 66.7% | – |
| css_css-ui | reftest | 347/500 | 69.4% | – |
| css_css-values | reftest | 35/69 | 50.7% | – |
| css_css-variables | reftest | 58/86 | 67.4% | – |
| css_css-view-transitions | reftest | 3/5 | 60.0% | – |
| css_css-viewport | reftest | 5/5 | 100.0% | – |
| css_css-will-change | reftest | 7/12 | 58.3% | – |
| css_css-writing-modes | reftest | 39/67 | 58.2% | – |
| css_cssom | reftest | 3/8 | 37.5% | – |
| css_cssom-view | reftest | 2/9 | 22.2% | – |
| css_filter-effects | reftest | 81/131 | 61.8% | – |
| css_mediaqueries | reftest | 7/8 | 87.5% | – |
| css_motion | reftest | 1/3 | 33.3% | – |
| css_selectors | reftest | 58/81 | 71.6% | – |
| dom | reftest | 1/2 | 50.0% | – |
| encoding | reftest | 1/1 | 100.0% | – |
| fetch | reftest | 7/7 | 100.0% | – |
| focus | reftest | 1/2 | 50.0% | – |
| html | reftest | 355/471 | 75.4% | – |
| html_semantics_forms_the-input-element | reftest | 15/16 | 93.8% | – |
| mathml | reftest | 92/99 | 92.9% | – |
| resize-observer | reftest | 1/1 | 100.0% | – |
| scroll-animations | reftest | 0/1 | 0.0% | – |
| selection | reftest | 2/2 | 100.0% | – |
| shadow-dom | reftest | 15/20 | 75.0% | – |
| svg | reftest | 75/177 | 42.4% | – |
| web-animations | reftest | 1/1 | 100.0% | – |
| webvtt | reftest | 0/2 | 0.0% | – |
| FileAPI | crashtest | 1/1 | 100.0% | – |
| css_CSS2 | crashtest | 27/27 | 100.0% | – |
| css_compositing | crashtest | 4/4 | 100.0% | – |
| css_css-anchor-position | crashtest | 34/34 | 100.0% | – |
| css_css-animations | crashtest | 17/17 | 100.0% | – |
| css_css-backgrounds | crashtest | 7/7 | 100.0% | – |
| css_css-borders | crashtest | 2/2 | 100.0% | – |
| css_css-break | crashtest | 116/117 | 99.1% | – |
| css_css-cascade | crashtest | 7/7 | 100.0% | – |
| css_css-color-adjust | crashtest | 1/1 | 100.0% | – |
| css_css-conditional | crashtest | 60/60 | 100.0% | – |
| css_css-contain | crashtest | 51/51 | 100.0% | – |
| css_css-display | crashtest | 2/2 | 100.0% | – |
| css_css-easing | crashtest | 1/1 | 100.0% | – |
| css_css-flexbox | crashtest | 25/25 | 100.0% | – |
| css_css-font-loading | crashtest | 1/1 | 100.0% | – |
| css_css-fonts | crashtest | 9/9 | 100.0% | – |
| css_css-gaps | crashtest | 16/16 | 100.0% | – |
| css_css-grid | crashtest | 27/28 | 96.4% | – |
| css_css-highlight-api | crashtest | 4/4 | 100.0% | – |
| css_css-images | crashtest | 6/6 | 100.0% | – |
| css_css-inline | crashtest | 7/7 | 100.0% | – |
| css_css-layout-api | crashtest | 0/11 | 0.0% | – |
| css_css-lists | crashtest | 13/13 | 100.0% | – |
| css_css-masking | crashtest | 2/2 | 100.0% | – |
| css_css-multicol | crashtest | 154/155 | 99.4% | – |
| css_css-nesting | crashtest | 6/6 | 100.0% | – |
| css_css-overflow | crashtest | 31/31 | 100.0% | – |
| css_css-page | crashtest | 11/11 | 100.0% | – |
| css_css-position | crashtest | 14/14 | 100.0% | – |
| css_css-properties-values-api | crashtest | 7/7 | 100.0% | – |
| css_css-pseudo | crashtest | 21/21 | 100.0% | – |
| css_css-ruby | crashtest | 4/4 | 100.0% | – |
| css_css-scroll-anchoring | crashtest | 3/3 | 100.0% | – |
| css_css-scroll-snap | crashtest | 2/2 | 100.0% | – |
| css_css-scrollbars | crashtest | 1/1 | 100.0% | – |
| css_css-shadow | crashtest | 1/1 | 100.0% | – |
| css_css-shapes | crashtest | 4/4 | 100.0% | – |
| css_css-sizing | crashtest | 7/7 | 100.0% | – |
| css_css-tables | crashtest | 35/35 | 100.0% | – |
| css_css-text | crashtest | 30/30 | 100.0% | – |
| css_css-text-decor | crashtest | 8/8 | 100.0% | – |
| css_css-transforms | crashtest | 22/22 | 100.0% | – |
| css_css-transitions | crashtest | 7/7 | 100.0% | – |
| css_css-typed-om | crashtest | 9/9 | 100.0% | – |
| css_css-ui | crashtest | 6/6 | 100.0% | – |
| css_css-values | crashtest | 20/20 | 100.0% | – |
| css_css-variables | crashtest | 4/4 | 100.0% | – |
| css_css-view-transitions | crashtest | 11/11 | 100.0% | – |
| css_css-viewport | crashtest | 8/8 | 100.0% | – |
| css_css-will-change | crashtest | 1/1 | 100.0% | – |
| css_css-writing-modes | crashtest | 12/12 | 100.0% | – |
| css_cssom | crashtest | 14/14 | 100.0% | – |
| css_cssom-view | crashtest | 1/1 | 100.0% | – |
| css_filter-effects | crashtest | 18/18 | 100.0% | – |
| css_mediaqueries | crashtest | 1/1 | 100.0% | – |
| css_motion | crashtest | 4/4 | 100.0% | – |
| css_selectors | crashtest | 17/17 | 100.0% | – |
| dom | crashtest | 20/21 | 95.2% | – |
| dom_events | crashtest | 2/2 | 100.0% | – |
| domparsing | crashtest | 3/3 | 100.0% | – |
| domxpath | crashtest | 2/2 | 100.0% | – |
| editing | crashtest | 119/119 | 100.0% | – |
| fetch | crashtest | 2/3 | 66.7% | – |
| focus | crashtest | 2/2 | 100.0% | – |
| fullscreen | crashtest | 1/1 | 100.0% | – |
| html | crashtest | 150/151 | 99.3% | – |
| html_semantics_forms_the-input-element | crashtest | 9/9 | 100.0% | – |
| mathml | crashtest | 44/44 | 100.0% | – |
| navigation-api | crashtest | 3/3 | 100.0% | – |
| scroll-animations | crashtest | 10/10 | 100.0% | – |
| selection | crashtest | 22/22 | 100.0% | – |
| service-workers | crashtest | 0/1 | 0.0% | – |
| shadow-dom | crashtest | 21/21 | 100.0% | – |
| streams | crashtest | 2/3 | 66.7% | – |
| svg | crashtest | 38/38 | 100.0% | – |
| trusted-types | crashtest | 1/1 | 100.0% | – |
| web-animations | crashtest | 16/16 | 100.0% | – |
| web-locks | crashtest | 0/1 | 0.0% | – |
| webaudio_audiobuffer | crashtest | 2/2 | 100.0% | – |
| webaudio_audiocontext | crashtest | 1/1 | 100.0% | – |
| webaudio_iirfilternode | crashtest | 1/1 | 100.0% | – |
| webaudio_mediaelementaudiosourcenode | crashtest | 2/2 | 100.0% | – |
| webaudio_oscillatornode | crashtest | 1/1 | 100.0% | – |
| webgl | crashtest | 1/1 | 100.0% | – |
| xml | crashtest | 7/7 | 100.0% | – |
| **total** | testharness | 924/3902 | 23.7% | 20012/27556 |
| **total** | reftest | 4684/8951 | 52.3% | – |
| **total** | crashtest | 1416/1436 | 98.6% | – |
| **total** | all | 7024/14289 | 49.2% | 20012/27556 |
