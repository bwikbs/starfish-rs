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

## Baseline — 2026-12-10, after Epic 97 (`ea76d1f`, release, `--jobs 6 --timeout 30`)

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

## Order of the next epics (E97-M7 decision)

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

## Per list

| Area | Kind | Pass | Rate | Subtests |
|---|---|---|---|---|
| 2dcontext | testharness | 36/634 | 5.7% | 60/686 |
| cookies | testharness | 1/4 | 25.0% | 2/3 |
| cors | testharness | 1/13 | 7.7% | 17/226 |
| csp | testharness | 25/76 | 32.9% | 27/95 |
| css_compositing | testharness | 1/3 | 33.3% | 3/35 |
| css_css-align | testharness | 6/21 | 28.6% | 26/268 |
| css_css-animations | testharness | 8/19 | 42.1% | 33/63 |
| css_css-backgrounds | testharness | 11/36 | 30.6% | 72/306 |
| css_css-backgrounds-3_dev_basic | testharness | 0/3 | 0.0% | 2/17 |
| css_css-box | testharness | 11/29 | 37.9% | 74/223 |
| css_css-cascade | testharness | 1/9 | 11.1% | 8/27 |
| css_css-color-3_dev_basic | testharness | 0/1 | 0.0% | 0/1 |
| css_css-color-4_dev_basic | testharness | 2/24 | 8.3% | 22/872 |
| css_css-color-adjust_dev_basic | testharness | 1/1 | 100.0% | 16/16 |
| css_css-display | testharness | 5/13 | 38.5% | 10/22 |
| css_css-flexbox | testharness | 27/88 | 30.7% | 91/225 |
| css_css-flexbox-1_dev_basic | testharness | 2/71 | 2.8% | 2/71 |
| css_css-font-loading | testharness | 0/2 | 0.0% | 0/2 |
| css_css-fonts | testharness | 2/10 | 20.0% | 18/45 |
| css_css-grid | testharness | 5/53 | 9.4% | 37/105 |
| css_css-images | testharness | 1/3 | 33.3% | 9/45 |
| css_css-inline | testharness | 2/3 | 66.7% | 9/17 |
| css_css-lists | testharness | 4/12 | 33.3% | 5/19 |
| css_css-logical | testharness | 14/51 | 27.5% | 123/477 |
| css_css-masking | testharness | 4/11 | 36.4% | 69/108 |
| css_css-nesting | testharness | 2/6 | 33.3% | 2/8 |
| css_css-overflow | testharness | 7/24 | 29.2% | 28/66 |
| css_css-position | testharness | 19/60 | 31.7% | 45/169 |
| css_css-pseudo | testharness | 1/2 | 50.0% | 1/2 |
| css_css-sizing | testharness | 8/30 | 26.7% | 50/111 |
| css_css-syntax | testharness | 4/11 | 36.4% | 41/57 |
| css_css-tables | testharness | 15/32 | 46.9% | 30/68 |
| css_css-text | testharness | 39/122 | 32.0% | 227/356 |
| css_css-text-decor | testharness | 3/6 | 50.0% | 13/33 |
| css_css-transforms | testharness | 2/15 | 13.3% | 12/72 |
| css_css-transforms-1_dev_basic | testharness | 0/3 | 0.0% | 0/3 |
| css_css-transitions | testharness | 4/21 | 19.0% | 12/86 |
| css_css-ui | testharness | 10/32 | 31.2% | 31/97 |
| css_css-values | testharness | 8/32 | 25.0% | 419/852 |
| css_css-variables | testharness | 5/16 | 31.2% | 15/56 |
| css_css-variables-1_dev_basic | testharness | 2/4 | 50.0% | 5/14 |
| css_css-will-change | testharness | 0/2 | 0.0% | 0/3 |
| css_css-writing-modes | testharness | 1/6 | 16.7% | 2/15 |
| css_css21_dev_basic | testharness | 17/37 | 45.9% | 17/45 |
| css_cssom | testharness | 7/54 | 13.0% | 45/153 |
| css_cssom-view | testharness | 9/41 | 22.0% | 204/266 |
| css_cssom-view-1_dev_basic | testharness | 7/16 | 43.8% | 87/104 |
| css_cssom_basic | testharness | 0/3 | 0.0% | 0/4 |
| css_cssom_view | testharness | 1/2 | 50.0% | 4/4 |
| css_filter-effects | testharness | 0/1 | 0.0% | 0/1 |
| css_selectors | testharness | 0/1 | 0.0% | 0/1 |
| css_selectors-3_dev_basic | testharness | 38/42 | 90.5% | 38/42 |
| css_selectors-4_dev_basic | testharness | 14/27 | 51.9% | 61/90 |
| css_shadow_basic | testharness | 1/22 | 4.5% | 1/25 |
| custom-elements | testharness | 0/24 | 0.0% | 4/128 |
| dom_abort | testharness | 0/5 | 0.0% | 5/19 |
| dom_basic | testharness | 19/179 | 10.6% | 297/1335 |
| dom_parsing_basic | testharness | 1/9 | 11.1% | 10/73 |
| fetch_basic | testharness | 0/61 | 0.0% | 75/538 |
| fileAPI | testharness | 0/6 | 0.0% | 0/11 |
| frame-ancestors | testharness | 0/11 | 0.0% | 0/12 |
| fullscreen | testharness | 0/5 | 0.0% | 0/8 |
| geolocation | testharness | 0/1 | 0.0% | 0/4 |
| html_allcollection | testharness | 0/2 | 0.0% | 1/43 |
| html_basic | testharness | 91/568 | 16.0% | 320/1690 |
| html_details | testharness | 0/8 | 0.0% | 5/74 |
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
| referrer-policy | testharness | 2/17 | 11.8% | 31/143 |
| selection | testharness | 0/51 | 0.0% | 0/52 |
| shadow_dom_basic | testharness | 7/32 | 21.9% | 15/214 |
| streams | testharness | 0/13 | 0.0% | 0/39 |
| svg_types | testharness | 0/6 | 0.0% | 0/6 |
| touch_events | testharness | 0/1 | 0.0% | – |
| uievents_wheel | testharness | 0/1 | 0.0% | 0/2 |
| url | testharness | 3/11 | 27.3% | 23/30 |
| web-animations | testharness | 1/1 | 100.0% | 3/3 |
| webaudio_analysernode | testharness | 0/11 | 0.0% | 14/40 |
| webaudio_audiobuffer | testharness | 0/5 | 0.0% | 15/33 |
| webaudio_audiobuffersourcenode | testharness | 0/25 | 0.0% | 43/98 |
| webaudio_audiocontext | testharness | 0/17 | 0.0% | 19/71 |
| webaudio_audionode | testharness | 0/10 | 0.0% | 25/51 |
| webaudio_audioparam | testharness | 0/46 | 0.0% | 124/259 |
| webaudio_audioworklet | testharness | 0/37 | 0.0% | – |
| webaudio_biquadfilternode | testharness | 0/16 | 0.0% | 71/106 |
| webaudio_channelmerger | testharness | 0/6 | 0.0% | 6/20 |
| webaudio_channelsplitter | testharness | 0/2 | 0.0% | 1/7 |
| webaudio_constantsourcenode | testharness | 0/5 | 0.0% | 15/33 |
| webaudio_convolvernode | testharness | 0/14 | 0.0% | 60/106 |
| webaudio_delaynode | testharness | 0/11 | 0.0% | 42/64 |
| webaudio_destinationnode | testharness | 0/1 | 0.0% | 0/1 |
| webaudio_dynamicscompressornode | testharness | 0/2 | 0.0% | 4/5 |
| webaudio_gainnode | testharness | 0/4 | 0.0% | 4/9 |
| webaudio_iirfilternode | testharness | 0/5 | 0.0% | 25/55 |
| webaudio_mediaelementaudiosourcenode | testharness | 0/3 | 0.0% | 0/1 |
| webaudio_mediastream | testharness | 0/4 | 0.0% | 0/6 |
| webaudio_offlineaudiocontext | testharness | 0/6 | 0.0% | 10/35 |
| webaudio_oscillatornode | testharness | 0/4 | 0.0% | 21/40 |
| webaudio_pannernode | testharness | 0/16 | 0.0% | 69/122 |
| webaudio_periodicwave | testharness | 0/2 | 0.0% | – |
| webaudio_processing_model | testharness | 0/3 | 0.0% | 0/3 |
| webaudio_root | testharness | 0/1 | 0.0% | 3/7 |
| webaudio_scriptprocessornode | testharness | 0/2 | 0.0% | 0/1 |
| webaudio_stereopanner | testharness | 0/4 | 0.0% | 25/43 |
| webaudio_waveshapernode | testharness | 0/7 | 0.0% | 12/36 |
| webcrypto | testharness | 0/93 | 0.0% | 27/39 |
| webrtc | testharness | 1/1 | 100.0% | 1/1 |
| websocket | testharness | 0/261 | 0.0% | 0/640 |
| webstorage | testharness | 3/34 | 8.8% | 24/75 |
| worker | testharness | 0/128 | 0.0% | 0/136 |
| x-frame-options | testharness | 0/5 | 0.0% | 0/147 |
| xhr_basic | testharness | 20/141 | 14.2% | 89/416 |
| FileAPI | reftest | 0/1 | 0.0% | – |
| content-security-policy | reftest | 1/1 | 100.0% | – |
| css_CSS2 | reftest | 1067/2936 | 36.3% | – |
| css_compositing | reftest | 10/21 | 47.6% | – |
| css_css-align | reftest | 5/14 | 35.7% | – |
| css_css-anchor-position | reftest | 6/8 | 75.0% | – |
| css_css-animations | reftest | 2/6 | 33.3% | – |
| css_css-backgrounds | reftest | 111/321 | 34.6% | – |
| css_css-borders | reftest | 14/23 | 60.9% | – |
| css_css-box | reftest | 0/2 | 0.0% | – |
| css_css-break | reftest | 11/34 | 32.4% | – |
| css_css-cascade | reftest | 7/11 | 63.6% | – |
| css_css-color | reftest | 54/139 | 38.8% | – |
| css_css-color-adjust | reftest | 1/13 | 7.7% | – |
| css_css-conditional | reftest | 38/75 | 50.7% | – |
| css_css-contain | reftest | 115/175 | 65.7% | – |
| css_css-content | reftest | 5/23 | 21.7% | – |
| css_css-counter-styles | reftest | 10/34 | 29.4% | – |
| css_css-display | reftest | 32/93 | 34.4% | – |
| css_css-flexbox | reftest | 256/517 | 49.5% | – |
| css_css-font-loading | reftest | 2/2 | 100.0% | – |
| css_css-fonts | reftest | 79/107 | 73.8% | – |
| css_css-forms | reftest | 1/2 | 50.0% | – |
| css_css-gaps | reftest | 9/16 | 56.2% | – |
| css_css-grid | reftest | 118/222 | 53.2% | – |
| css_css-highlight-api | reftest | 4/12 | 33.3% | – |
| css_css-image-animation | reftest | 2/4 | 50.0% | – |
| css_css-images | reftest | 71/99 | 71.7% | – |
| css_css-inline | reftest | 35/51 | 68.6% | – |
| css_css-layout-api | reftest | 0/8 | 0.0% | – |
| css_css-lists | reftest | 25/43 | 58.1% | – |
| css_css-logical | reftest | 1/5 | 20.0% | – |
| css_css-masking | reftest | 63/174 | 36.2% | – |
| css_css-multicol | reftest | 51/79 | 64.6% | – |
| css_css-namespaces | reftest | 3/8 | 37.5% | – |
| css_css-nesting | reftest | 2/7 | 28.6% | – |
| css_css-overflow | reftest | 73/137 | 53.3% | – |
| css_css-paint-api | reftest | 0/4 | 0.0% | – |
| css_css-position | reftest | 25/108 | 23.1% | – |
| css_css-properties-values-api | reftest | 1/1 | 100.0% | – |
| css_css-pseudo | reftest | 62/96 | 64.6% | – |
| css_css-rhythm | reftest | 1/1 | 100.0% | – |
| css_css-ruby | reftest | 19/37 | 51.4% | – |
| css_css-scroll-snap | reftest | 1/1 | 100.0% | – |
| css_css-scrollbars | reftest | 9/12 | 75.0% | – |
| css_css-shadow | reftest | 7/48 | 14.6% | – |
| css_css-shapes | reftest | 6/13 | 46.2% | – |
| css_css-sizing | reftest | 33/288 | 11.5% | – |
| css_css-syntax | reftest | 1/1 | 100.0% | – |
| css_css-tables | reftest | 24/82 | 29.3% | – |
| css_css-text | reftest | 246/607 | 40.5% | – |
| css_css-text-decor | reftest | 49/78 | 62.8% | – |
| css_css-transforms | reftest | 181/362 | 50.0% | – |
| css_css-transitions | reftest | 2/3 | 66.7% | – |
| css_css-ui | reftest | 347/500 | 69.4% | – |
| css_css-values | reftest | 33/69 | 47.8% | – |
| css_css-variables | reftest | 58/86 | 67.4% | – |
| css_css-view-transitions | reftest | 3/5 | 60.0% | – |
| css_css-viewport | reftest | 5/5 | 100.0% | – |
| css_css-will-change | reftest | 6/12 | 50.0% | – |
| css_css-writing-modes | reftest | 42/67 | 62.7% | – |
| css_cssom | reftest | 1/8 | 12.5% | – |
| css_cssom-view | reftest | 2/9 | 22.2% | – |
| css_filter-effects | reftest | 78/131 | 59.5% | – |
| css_mediaqueries | reftest | 4/8 | 50.0% | – |
| css_motion | reftest | 1/3 | 33.3% | – |
| css_selectors | reftest | 41/81 | 50.6% | – |
| dom | reftest | 0/2 | 0.0% | – |
| encoding | reftest | 1/1 | 100.0% | – |
| fetch | reftest | 7/7 | 100.0% | – |
| focus | reftest | 1/2 | 50.0% | – |
| html | reftest | 335/471 | 71.1% | – |
| html_semantics_forms_the-input-element | reftest | 14/16 | 87.5% | – |
| mathml | reftest | 85/99 | 85.9% | – |
| resize-observer | reftest | 1/1 | 100.0% | – |
| scroll-animations | reftest | 0/1 | 0.0% | – |
| selection | reftest | 2/2 | 100.0% | – |
| shadow-dom | reftest | 4/20 | 20.0% | – |
| svg | reftest | 72/177 | 40.7% | – |
| web-animations | reftest | 1/1 | 100.0% | – |
| webvtt | reftest | 0/2 | 0.0% | – |
| FileAPI | crashtest | 1/1 | 100.0% | – |
| css_CSS2 | crashtest | 26/27 | 96.3% | – |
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
| css_css-grid | crashtest | 28/28 | 100.0% | – |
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
| **total** | testharness | 543/3879 | 14.0% | 3675/14080 |
| **total** | reftest | 4095/8951 | 45.7% | – |
| **total** | crashtest | 1416/1436 | 98.6% | – |
| **total** | all | 6054/14266 | 42.4% | 3675/14080 |
