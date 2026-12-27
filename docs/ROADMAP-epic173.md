# Roadmap — Epic 173: a faster script engine

On heavy sites half of the processor time goes into running scripts and collecting what they leave. Both have become
cheaper.

| Milestone | What | Where | ✅ |
|---|---|---|---|
| **E173-M1** | An environment (the variables of a function or block that closures see) is one object with two allocations. It was two objects and up to six allocations. | `third_party/boa_engine` (`environments/runtime/`) | ✅ |
| **E173-M2** | A property that is added (`this.x = x`, `{ a: 1 }`) no longer goes through all steps of the specification: a set remembers which prototypes had nothing to say. | `vm/inline_cache/mod.rs` (`add`), `object/jsobject.rs` (`can_add`) | ✅ |
| **E173-M3** | `cargo build --release` optimizes across crates (`lto = "fat"`, one codegen unit). | `Cargo.toml` | ✅ |
| **E173-M4** | Less for the collector: shapes have numbers, so inline caches hold no weak references and take their space when first used; class prototypes and objects made with `defineProperty` have one shape, not one for each property; the second marking looks only at what was dead; the heap grows 2.5 times between collections, not twice. | `object/shape/`, `third_party/boa_gc` | ✅ |

## Measured

Loops of 200,000 to 2,000,000 rounds, ms:

| | before | after |
|---|---|---|
| 300,000 closures made | 250 | 112 |
| 200,000 objects with a getter and a setter made and called | 317 | 141 |
| 300,000 rounds of a closure over the counter of a loop | 194 | 78 |
| 500,000 `{ a: i, b: 2, c: [i] }` | 250 | 160 |
| 200,000 `new B()`, two classes, two properties | 299 | 167 |
| 2,000,000 calls of a function; of a method; of one of the prototype | 281; 368; 322 | 230; 284; 249 |
| 2,000,000 times two properties read and one written | 251 | 195 |
| 40 empty frames | 2.0 s, 417 MB | 1.5 s, 335 MB |
| the program, stripped | 43.9 MB | 34.4 MB |

Processor time to load, by turns, three or four runs each, means: chosun 14.9 → 13.5 s, wired 33.8 → 28.6 s. theverge
28.7 → 24.8 s, but it takes 21 to 25 s or 27 to 33 s with either engine, as the page differs between loads. Memory: 85 to 190 MB
less of 1.2 to 2.0 GB.

## The standard's own tests

test262 (54,406 files at 2026-12-25, without `intl402`; strict and not): 97,250 runs, 93,954 pass (96.6 %), each with the
same result before and after, and again with a collector that runs twenty times as often. The suite is not in this
repository; until now it had not been run.

## Not done

- Tests of test262 that end or hang the process (29): `Atomics` on a buffer that shrinks, `continue` to the first of two
  labels, `using`. Epic 174.
- A full build takes 214 s, not 55. While working, set `CARGO_PROFILE_RELEASE_LTO=false` and
  `CARGO_PROFILE_RELEASE_CODEGEN_UNITS=16` (not `off`: that also turns off what is usual within a crate).
- Every `function` still gets its `prototype` object when it is made, wanted or not.
- A page 20,000 pixels high is painted at once, with a layer of 100 MB for each level of clips: a third of the memory of
  `render` on theverge.
