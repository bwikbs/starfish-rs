# Roadmap — Epic 165: WebAssembly

A non-goal until now (`docs/PARITY.md`, B14); the user decided on 2026-12-24 to support it. The interpreter is
`wasmi` 2.0.6 (MIT / Apache-2.0): Rust only, no JIT.

## Milestones

| Milestone | What | Where | ✅ |
|---|---|---|---|
| **E165-M1** | Feature `wasm`, on by default. `WebAssembly.Module`, `Instance`, `Memory`, `Table`, `Global`, the three error classes, `validate`, `compile`, `instantiate`. | `js/src/wasm/` | ✅ |
| **E165-M2** | `memory.buffer` is the memory of the module, not a copy of it. | `third_party/boa_engine` (`JsArrayBuffer::lent`), `js/src/wasm/mod.rs` (`buffer`, `settle`) | ✅ |
| **E165-M3** | `compileStreaming`, `instantiateStreaming`; `script-src` is asked (`'wasm-unsafe-eval'`). | `js/src/wasm/wasm.js`, `net/src/csp.rs` | ✅ |
| **E165-M4** | A module is cloned to workers and frames, not to storage. A response may have 128 MB (10 before). | `js/src/worker/clone.rs`, `net/src/http.rs` | ✅ |

## How it works

- **A module that calls a script stops there.** The import returns an error to `wasmi`, which gives the call back
  (`call_resumable`). The script runs while nobody holds the store, and the module goes on with its result. So a script
  may call the module again or let its memory grow, and what it throws leaves the module as it is.
- **`start`.** `wasmi` would run it in a way that cannot stop. `binary.rs` makes it an export with a name of its own, and
  the call is ours. The same file reads the order of the imports and exports, and the index of a function (its `name`).
- **The buffer.** A memory moves only when it grows: in `grow()` or while a module runs. `settle` comes after both, before
  the next script, and detaches the buffers that are over the old place. This is what the only `unsafe` here stands on;
  whoever adds a way to run a module has to call it.
- **Validated at once, translated when called.** Most of a large module never runs.
- One store for each script context: the frames of a page share it, a worker has its own. It goes with the page.
- **64-bit addresses, SIMD, several memories, tail calls** come with `wasmi`.

## Checked with

`js/src/wasm/test.js` prints the same lines in `node` (V8) and here. Each byte of its module, cut or changed, is
refused or runs. Four libraries, not in the repository, gave what Chrome gave:

| Library | What | Chrome, ms | Here, ms |
|---|---|---|---|
| sql.js 1.13 (SQLite) | 2,000 inserts and a query | 33 | 80 |
| resvg-wasm 2.6 (Rust) | an SVG to pixels and PNG | 35 | 121 |
| vscode-oniguruma 2.0 | three expressions over a line | 10 | 22 |
| esbuild-wasm 0.25 (Go, 12 MB) | a line of TypeScript | 208 | 199 |

The times are with compilation, one run each. `fib(30)` takes 24 ms, a call into a module 0.24 µs, out of it 0.41 µs.

## What it costs

- The binary: 48.2 → 51.7 MB as built.
- About 1 ms for each script context (a page with 60 frames that have a script: 5.13 → 5.20 s of processor time).
- Reading and writing typed arrays is not slower (three runs by turns).

## WPT

New lists: `wasm_jsapi` 58 of 164 (subtests 1,922 of 2,452), `wasm_webapi` 27 of 56 (560 of 585), `wasm_serialization` 9 of 26 (29 of 60).
`wasm/core` is not a list here (its baseline would be tens of megabytes): 105 of 258. What
fails there needs GC types, typed function references or exceptions; many of its tests wrap each check in such a
module. The other 340 lists: as before, nothing lost.

## Not done

- **Exceptions (`Tag`, `Exception`), GC, typed function references:** `wasmi` has none. Modules of Kotlin and Dart, and C++ built
  with wasm exceptions, do not compile; `WebAssembly.validate()` says so.
- **Threads:** `shared: true` is a `TypeError`.
- `import … from 'x.wasm'`, string builtins, JSPI, `WebAssembly.Function` and `type()`, `toResizableBuffer()`.
- Nothing in a store is freed before the page goes; a string or number given as an `externref` is kept each time.
- A module sent to a frame of another origin arrives; it should be a `messageerror`.
- A subclass from another realm without a `prototype` gets the wrong one (`proto-from-ctor-realm.html`).
