# Roadmap — Epic 154: what sites ask for and do not find

Runs after Epic 153. The engine had been held against the tests of the features it has.
This epic starts at the other end: which interfaces and members Chrome has and this engine
does not, and what the scripts of forty well-known sites run into.

## Milestones

| Milestone | What | Where | ✅ |
|---|---|---|---|
| **E154-M1** | Scripts that no parser started run, also under `'strict-dynamic'`; errors of parsing and linking name file and place. | `js/src/dom/` | ✅ |
| **E154-M2** | `Intl` and the `toLocale…` methods in the default build, for nine languages, without ICU. | `js/src/intl/` | ✅ |
| **E154-M3** | `ElementInternals`, `:state()`, `:defined`; `form:invalid`; required checkboxes and radio buttons; `adoptedStyleSheets` hears of its changes. | `js/src/dom/custom_elements.rs`, `style/src/matching.rs` | ✅ |
| **E154-M4** | What forty sites met: `popover` and `command` in full, `currentScript` in microtasks, raw text in `innerHTML`, `CompressionStream`, `Error.captureStackTrace`. | `js/src/dom/{html,streams}.js`, `js/src/dom/{script,write,compression}.rs` | ✅ |
| **E154-M5** | A small change restyles little, also with `:has()`, `:host`, `:nth-child(… of S)`, `:popover-open`, counters, quotes and shadow trees elsewhere. Custom properties are shared. The blur works on rows. | `style/src/{restyle_mutation,custom,counters,cascade}.rs`, `paint/src/raster.rs` | ✅ |

## The words of `Intl`

`js/src/intl/*.json` hold the names, patterns and signs of `en`, `en-GB` (what differs),
`ko`, `ja`, `zh`, `zh-TW`, `de`, `fr` and `es`: what the `Intl` of Chrome, which has CLDR,
answers for them. Another language gets those of `en`. To add one, ask the same of Chrome and add
the file to `LOCALES`. The feature `intl` still replaces all this by ICU4X, with all languages.

## The forty sites

Loaded once by plain GET, here and in Chrome. What they look for and do not find, by the number of
sites. Nearly all look before they use it, and go on without it.

| Missing | Sites |
|---|---|
| `navigator.connection` | 16 |
| `trustedTypes` | 15 |
| `navigator.userAgentData` | 13 |
| `SuppressedError`, `window.chrome` | 8 |
| `navigation` | 7 |
| `Notification`, IndexedDB (feature `idb`) | 6 |
| `PerformanceEventTiming`, `navigator.scheduling` | 5 |
| `external`, `cookieStore`, `deviceMemory`, `featurePolicy` | 4 |
| `gpu`, `caches`, `SharedWorker` | 3 |
| `serviceWorker`, `locks`, `RTCPeerConnection`, `WebAssembly`, `MediaSource`, `ScrollTimeline`, `requestVideoFrameCallback` | 2 |

Errors that are left: bbc.com posts a `MessagePort` to a `Worker`; news.naver.com wants a browser
it knows in the User-Agent; yna.co.kr and samsung.com need IndexedDB; open.spotify.com ends in an
error of React. Six sites answered with a page for robots and were left alone.

## Speed

Seconds until `starfish render` has the page, four at a time on one machine; what the network and
the page's own timers take is in it, so single numbers vary by a few seconds.

| Site | Before | After | CPU, after |
|---|---|---|---|
| tailwindcss.com | 100 | 21 | 10 |
| stripe.com | > 50 | 34 | 27 |
| vercel.com | > 50 | 37 | 21 |
| react.dev | 18 | 8 | 5 |
| ikea.com | 47 | 33 | 15 |
| bbc.com | > 50 | 49 | 27 |

bbc.com now spends its time in its own scripts and in collecting garbage.

`restyle_mutation` answers 87 % of random changes, in the documents that had 62 % before the
counters and `:has()` were done. The random test
(`style/tests/e103_restyle_mutation.rs`, `E103_SEEDS=60`) makes 132,000 of them in eleven documents
and compares each with the full cascade.

## Not done

- **WebAssembly.** Needs an interpreter: `wasmi` is the candidate (pure Rust, no JIT). Its memory
  must be a Boa `ArrayBuffer` without a copy, which is the hard part.
- **WebGL and WebGPU.** Need a rasteriser of triangles in software, or a GPU.
- **Service Workers.** Need a store for scripts and caches, and a place in the loader in front of the
  network. `caches` comes with them.
- **IndexedDB in the default build.** It works (`idb`); on by default it writes to the disk of who
  embeds the engine, so that is for them to decide.
- **`MessagePort` to a `Worker`.** Ports are objects of one thread; both ends need a channel.
- **The User-Agent.** Some sites serve only browsers they know. Saying to be Chrome is a decision, not a
  repair.
- An element *in* a shadow tree, or in a slot, still restyles the page as a whole, as does a nested `:has()`.
- An empty inline element has no `getClientRects()`; Chrome gives one of no width.
- In quirks mode the names of classes and ids still differ by case; in browsers they do not.
