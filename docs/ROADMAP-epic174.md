# Roadmap — Epic 174: scripts that end or hang the process

Epic 173 ran test262 for the first time and left 29 tests that end or hang the process. A page must not be able to do
either. A second look for the same kinds of fault, with scripts of our own, found more.

| Milestone | What | Where | ✅ |
|---|---|---|---|
| **E174-M1** | `Atomics.*` looks at the buffer again after its arguments ran: a buffer that has shrunk is a `RangeError` or a `TypeError`. | `third_party/boa_engine` (`builtins/atomics/mod.rs`) | ✅ |
| **E174-M2** | `a: b: for (…) { continue a; }` goes on with the loop. It began the loop anew, for ever. | `bytecompiler/statement/continue.rs` | ✅ |
| **E174-M3** | The names of `using` and `await using` have a place in functions, `eval` and scripts, and are constants. | `third_party/boa_ast` (`scope_analyzer.rs`) | ✅ |
| **E174-M4** | An array iterator is not borrowed while it reads the array, which may call it. | `builtins/array/array_iterator.rs` | ✅ |
| **E174-M5** | A variable that `eval` adds belongs to one call of the function. All calls share one `Scope`, so another call found a name with no place (a panic), or one that was "not initialized", in place of the variable further out. | `environments/runtime/`, `boa_ast` (`scope.rs`) | ✅ |
| **E174-M6** | A string has at most 2^29 − 24 code units, as in V8, and a longer one is a `RangeError`: `for (;;) s += s` took all memory. `join` and `JSON.stringify` do not make room at once for the 2^53 − 1 elements an object may claim to have. | `builtins/string/mod.rs` (`check_length`, `Substituted`), `array`, `json`, `regexp`, `value/operations.rs` | ✅ |

Tests: `crates/js/tests/boa_patches.rs`.

## Measured

test262 (`3bdf15a6`, 2026-12-21, without `intl402` and `Temporal`; strict and not), 87,820 runs with a runner of this epic,
so the counts are not those of Epic 173:

| | before | after |
|---|---|---|
| pass | 84,151 | 84,188 |
| fail | 3,614 | 3,632 |
| end the process | 51 | 0 |
| hang (20 s) | 4 | 0 |

These 55 runs are the 29 tests. 33 of them pass now, and 22 fail: they want `using` to
dispose, or to be refused at the top level of an `eval`. Four runs that failed pass; nothing that passed fails.
Loops over iterators, `+=`, templates, `replace`, `join`, `eval` and `with` take as long as before. The WPT lists were not
run for this epic.

## Not done

- **`using` disposes of nothing.** `using x = …` binds the name and never calls `[Symbol.dispose]()`, and says nothing about
  it; `await using` is mostly a syntax error. `DisposableStack` and `SuppressedError` are missing. A script that tests for
  `Symbol.dispose` finds it.
- The runner for test262 is not in the repository.
- A page can still use up the memory with many strings or arrays; there is no limit for all of the heap.
