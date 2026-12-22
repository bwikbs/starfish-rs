# Roadmap — Epic 147: ES modules

Runs after Epic 143, beside Epics 145 to 150. Sites made with a bundler (Vite,
VitePress, SvelteKit) or with an import map load their code as modules, and the
engine ran none of it: `<script type=module>` was skipped, and the `nomodule`
bundle for old browsers ran in its place.

## What is guaranteed now

Whatever a page does to its built-ins:

- A module is loaded only if the policy of the page allows each URL on the way to
  it. The script of a worker and what a module worker imports have to be allowed by
  the policy of the page that made it (`worker-src`), what it `import()`s by its own:
  that of its response, or of the page for a `blob:` or `data:` one.
- The script of a worker comes from the origin of its URL, over all redirects.
- A module of another origin is asked for with CORS, and its server has to agree.
- A `file:` URL is loaded for a page that is a file itself, for no other. Boa never
  reads a file by itself.
- A module needs its MIME type and, where one is given, its `integrity`.
- The error of a module that could not be fetched does not tell why the server
  refused it.

## Where it stands

The 238 testharness files of the area; 33 of them are parts of other tests and never
report. At the baseline 6 passed, now 160 do; the subtests went from 146 to 673.
Three more did (`{json,text}-module/repeated-imports`, `dynamic-imports-fetch-error`),
one subtest each: they want a failed fetch to be kept, which Chrome does not do.

| Cause | Tests | Files | Passed before | Pass now |
|---|---|---|---|---|
| no module scripts, `import()` or `import.meta` (M1, M3) | `the-script-element/{module,microtasks,execution-timing,import-attributes}/*`, `nomodule-*` | 125 | 5 | 90 |
| no JSON, CSS or text modules (M3) | `{json,css,text}-module/*`, `connect-src-json-import-*` | 52 | 1 | 33 |
| no import maps (M4) | `import-maps/*` | 46 | 0 | 37 |
| shared and `data:` workers, `document.write()` (M5) | `workers/modules/*`, `document-write/module-*` | 15 | 0 | 0 |

Of tests outside of this list, `workers/modules/dedicated-worker-import*`,
`preload/modulepreload-sri*`, the `*.any.worker-module.html` of the area and
several form tests that are written as modules pass now. The 77 files of `url/`:
8 → 37 (1708 → 2796 subtests).

`render-blocking/remove-element-unblocks-rendering.optional` has 1 of 8 subtests
where it had 4: a module that never ran could not be late.

Pages of vuejs.org, svelte.dev, preactjs.com and astro.build start their modules, and
Vue, React, Preact and Lit run from a CDN through an import map.

## Design

- **M1** (`third_party/boa_engine/src/module/`): linking and evaluating a graph keep
  a list of the modules they are in instead of calling themselves for each import.
  Cycles that fail to link, `await` in a cycle, a throw after an `await` and a module
  imported while it runs end as ECMA-262 says. A host can load a graph itself
  (`requests`, `set_loaded`) and take each `import()` (`ModuleLoader::import_call`).
- **M2** (`net/src/together.rs`): `together` runs several requests that each follow
  rules of their own, with the first request of each sent at the same time
  (`ResourceLoader::request_many`). It asks each of them what it wants first, with a
  loader that notes the request and fails.
- **M3** (`js/src/dom/module.rs`): `ask` is the one place that decides whether a
  module may be loaded and read. `fill` puts modules into the module map of the
  document (by URL and type). `load` loads graphs level by level, each level
  together, before Boa links them. The parser's steps (`collect::What`) are: a
  classic script, an import map, the load of a module script's graph, and after
  `End`, where the document gets `interactive`, the `defer` scripts and the modules
  in their order. An `import()` that needs a request goes on in a task of its own;
  those made before it runs are loaded together. A script keeps its base URL and
  what it is asked for with (`Origin`) for its `import()`s.
- **M4** (`js/src/importmap.rs`): parsing, merging and resolution of import maps, as
  pure functions. What was resolved stays, whatever a later map says.
- **M5**: `<link rel=modulepreload>` fills the module map; the links beside a module
  script are loaded with it. A module worker has a module map of its own.
- **M7**, after a review against Chrome: modules as minifiers write them
  (`third_party/boa_parser`); an export is resolved once for each module, without a
  native call for each `export *`; the tasks of the engine are not among the timers a
  page can clear; a module that could not be fetched is asked for again, as in Chrome
  (HTML keeps it); a module that `document.write()` makes runs in its place among the
  deferred ones.
- **M6** (`js/src/dom/url.rs`): the setters of `URL`, which the routers of these
  sites use, over the `quirks` of the `url` crate; `searchParams` is live.

A page of 500 modules takes 0.17 s, one of 2000 takes 0.31 s, a chain of 4000
imports 0.32 s (release build, local files, the start of the engine included).

## Milestones

| # | What | Files | Check | Status |
|---|---|---|---|---|
| **E147-M1** | Module graphs of any length and shape in Boa. | `third_party/boa_engine/src/{module,script,vm}` | `js/tests/boa_patches.rs` | ✅ |
| **E147-M2** | Requests sent together; `'strict-dynamic'`, `integrity`. | `net/src/{together,router,csp,loader,data}.rs` | their tests | ✅ |
| **E147-M3** | Module scripts, `import()`, JSON, CSS and text modules, `nomodule`. | `js/src/dom/{module,script}.rs`, `js/src/{collect,lib,frames}.rs` | `js/tests/e147_modules.rs`, `the-script-element/module/*` | ✅ |
| **E147-M4** | Import maps. | `js/src/importmap.rs` | `import-maps/*` | ✅ |
| **E147-M5** | `modulepreload`, module workers, modules in frames. | `js/src/dom/resource.rs`, `js/src/worker/` | `preload/modulepreload*`, `workers/modules/*` | ✅ |
| **E147-M6** | The parts of a `URL`; live `searchParams`. | `js/src/dom/url.rs` | `url/*` | ✅ |
| **E147-M7** | What a review against Chrome found: the grammar, workers, timers, failed fetches, written modules, long chains of re-exports. | `third_party/boa_{parser,engine}`, `js/src/dom/{module,script,timer,url}.rs`, `js/src/worker/` | `js/tests/{boa_patches,e147_modules}.rs` | ✅ |
| **E147-M8** | Integration. | | | |

## Left

- With Epic 145: `ask` has to call `starfish_net::fetch::fetch`. That brings the
  `Referer` and `referrerpolicy` of modules (`referrer-*`, `module-import-referrer`,
  `modulepreload-referrer*`), their `Accept` header (`http-accept-header`) and
  `credentials: 'omit'` of a worker. A classic script of another origin that the page
  may not read has to give its `import()`s the base URL `about:blank` (`base-url`),
  and `'strict-dynamic'` should hold for classic scripts too.
- The loader is synchronous: a slow module does not let a fast one overtake it
  (`inline-async-execorder`), and an import map cannot come while a graph loads
  (`resolution-consistency-*`). A timer does not run while a module is on its way
  (`delay-load-event`).
- A worker has a cookie jar of its own (`dedicated-worker-options-credentials`).
  There are no shared workers, service workers or worklets.
- `document.write()` into a frame does not wait for the scripts it writes
  (`bare-specifiers`, `data-url-specifiers`, `http-url-like-specifiers`).
- `'unsafe-hashes'` for `on*` attributes (`string-compilation-nonce-*`); the active
  script of a promise job (`string-compilation-of-promise-result`); lines of inline
  scripts in errors (`evaluation-error-5`); the base URL of a CSS module.
- In an import map, two keys that are the same URL: the last in the text should win,
  here it is the last in the order of the keys.
- A module script with thousands of top-level names takes long to compile: Boa looks
  a name up in a list. A function with as many does, too.
- WebAssembly modules and Resource Timing are not there.
