# Roadmap — Epic 107: core web-compat gaps (DOM, CSS, XML, panics)

Tracking issue #2, epic issue #13. Added by E97-M7: the WPT baseline
(`docs/WPT.md`) showed that most failing testharness subtests and most broken
real pages come from basic DOM / CSS / parsing gaps that no planned epic owned
(the `E107` rows of `docs/PARITY.md`). It runs before Epics 98–102.

Baseline numbers this epic answers to (all from `tests/wpt/baseline/`):

| List | Baseline |
|------|----------|
| th `dom_basic` | 19 / 179 tests, 297 / 1,335 subtests |
| th `html_basic` | 91 / 568, 320 / 1,690 |
| th `css_css-values` | 8 / 32, 419 / 852 |
| th `css_css-color-4_dev_basic` | 2 / 24, 22 / 872 |
| th `css_cssom` | 7 / 54, 45 / 153 |
| th `css_css-logical` | 14 / 51, 123 / 477 |
| ref `css_CSS2` | 1,067 / 2,936 (`.xht`: 962 / 2,734) |
| crash + ref panics | 13 |

## C++ reference (bwikbs/starfish `bfb7295`, read only — no code is copied)

`docs/Spec.md` sections behind the `E107` rows of `docs/PARITY.md`; C++
sources as each milestone's design note names them (e.g. `src/core/dom/`,
`src/core/css/`, `src/core/parser/`). Read with
`git -C ~/workspace/work_lwe/work1/starfish show bfb7295:<path>`.

## Interfaces (landed in M1)

- `starfish_html::parse_xml(text) -> Document` (`html/src/xml.rs`, a stub
  calling the HTML parser). `Page::load*` uses it for URLs ending in `.xht`,
  `.xhtml`, `.xml` (shortcut: by extension, not Content-Type).
- `Stylesheet::imports: Vec<String>` (`css/src/model.rs`): `@import` URLs in
  source order, unresolved, empty until M5 parses them. The page loader
  (`paint` `push_with_imports`) fetches each against the importing sheet's
  URL, recursively (depth ≤ 8), and cascades it before the importing sheet.
- `ComputedStyle::order: i32` (initial 0): M5 parses `order`, M2 uses it in
  flex layout.

## Milestones

Each milestone owns its files; new tests go in `#[cfg(test)] mod e107_tests`
at the end of a file you own (not `layout/src/lib.rs`). Each writes
`docs/design/E107-Mk.md` with a "C++ reference" section. WPT: run the lists
you target before and after with `--jobs 3` and your own `--port-offset`
(M2 100, M3 200, M4 300, M5 400, M6 500), and check
`starfish wpt report <your results> --baseline tests/wpt/baseline` shows no
regression in them.

| Milestone | Scope | Files | Done-when | Status |
|-----------|-------|-------|-----------|--------|
| **E107-M1** | **Plan** + interfaces above. | `html/src/{lib,xml}.rs` (stub), `css/src/{model,parser}.rs` (`imports` field), `paint/src/lib.rs` (`push_with_imports`, XML dispatch), `style/src/computed.rs` (`order` field), docs | builds; renders byte-identical; import order tested | ✅ |
| **E107-M2** | **Engine panics + flex `order`**: fix all 13 panics listed in `docs/WPT.md` (root causes, not `catch_unwind`), each with a regression test; `order` in flex item ordering (painting order follows too). | `layout` (and, only for a panic whose site is there, the smallest fix in `paint/src/{display,raster}.rs` — report it) | 13 URLs no longer crash (re-run them); one test per panic; `order` tested; `css_css-flexbox` reftest not lower | ✅ |
| **E107-M3** | **XML / XHTML parsing**: a namespace-aware XML parser behind `parse_xml` producing the same `Document` (HTML elements in the XHTML namespace behave as HTML: case-sensitive names, self-closing tags, CDATA, entities incl. the predefined five + numeric, `<?xml …?>` / PI / comments / DOCTYPE skipped); a well-formedness error gives the XML parser's error page shape a browser would (or, as a shortcut, falls back to the HTML parser — document it). | `html/src/xml.rs` (+ new files in `html/src/` if needed) | `ref:css_CSS2` `.xht` pass count up (report before / after); unit tests for the constructs above; `.html` renders unchanged | ✅ |
| **E107-M4** | **DOM interfaces and events**: interface objects on the global (`Node`, `Element`, `HTMLElement` + common `HTML*Element`, `Text`, `Comment`, `Document`, `DocumentFragment`, `Attr`, `DOMException`, `EventTarget`, `Event` family) with working `instanceof` / constructors where the spec has them (`new Comment()`, `new Text()`, `new Event()`, `new CustomEvent()`, `new DOMException()`, UI / Mouse / Keyboard / Focus / Input event constructors), `document.createEvent` + `init*Event`, `createElementNS` / `getAttributeNS` family, the member gaps the PARITY D2–D4 / V1–V3 / V6 / WS3 rows list (`getRootNode`, `isEqualNode`, `normalize`, `replaceChildren`, `hidden`, `tabIndex`, `click()`, `innerText`, `composedPath`, …), `atob` / `btoa` stays with E98. | `js` except `dom/{computed,cssom,style}.rs` | `th:dom_basic`, `th:html_basic`, `th:shadow_dom_basic`, `th:custom-elements` subtests up (before / after); unit tests per gap | ⬜ |
| **E107-M5** | **CSS values, properties, at-rules, media**: length units `pt pc cm mm in Q ex ch` (+ `vi vb` / `lh` if cheap), `@import` parsing into `Stylesheet::imports` (+ media on imports if cheap), `@namespace` skipped correctly, missing properties (`order`, `flex-flow`, `inset` shorthands, per-corner `border-*-radius`, `grid-template`, `grid-auto-rows/columns`, `cursor`, `user-select`, `-webkit-` aliases of flex / transform / transition), media features (`color`, `grid`, `scripting`, `update`, `overflow-*`, `device-*`, `dpi` / `dpcm`), CSS logical properties gaps (PARITY C3). | `css` except `css/src/color.rs`; `style` | `th:css_css-values`, `th:css_css-logical`, `th:css_mediaqueries*`, related reftests up; demo / examples byte-identical (or explained) | ✅ |
| **E107-M6** | **Colour parsing and serialisation**: CSS Color 4 syntax (space-separated `rgb()` / `hsl()` with `/ alpha`, `hwb()`, `lab()` / `lch()` / `oklab()` / `oklch()`, `color()` sRGB family, `color-mix()` if cheap, `none`), and CSSOM serialisation of colours / computed values as browsers do (`rgb(…)` / `rgba(…)`, `getComputedStyle`, `style.color` round trip), plus CSSOM gaps of PARITY D9 / C19. | `css/src/color.rs`; `js/src/dom/{computed,cssom,style}.rs` | `th:css_css-color-4_dev_basic`, `th:css_cssom` subtests up; tested | ✅ |
| **E107-M7** | **Integration**: run every WPT list against `tests/wpt/baseline/` (no regressions; refresh the baseline), `docs/WPT.md`, `docs/PARITY.md`, `docs/examples/e107.html`, `docs/BENCH.md`, `docs/HANDOFF.md`. | docs, `tests/wpt/baseline/` | covered by the milestone tests | ⬜ |

Common done-when (every milestone): `cargo test --workspace` passes with no
warnings; `tests/golden/demo.png` byte-identical; window smoke test exits
124; no release `bench` regression; no WPT regression in the lists you ran.

## Test pages

WPT: `docs/WPT.md` "Running"; the shared pinned checkout for this machine is
`WPT_DIR=/tmp/claude-1000/s/814874231152/scratchpad/wpt` (scratch; recreate
with `tools/wpt/fetch.sh` if it is gone). Real-site copies: `docs/HANDOFF.md`
§4.3.

## Non-goals (deferred)

- Encoding detection, `atob` / `btoa`, Blob / Fetch / CORS (Epic 98);
  iframes (Epic 99); SVG DOM (Epic 100); workers / WebSocket (Epic 102).
- HTTPS test URLs (WPT certificate trust).
- XSLT, external DTDs.
