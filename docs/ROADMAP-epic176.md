# Roadmap — Epic 176: bytes as text, and iterators side by side

What Chrome has and test262 found missing after Epic 175.

| Milestone | What | Where | ✅ |
|---|---|---|---|
| **E176-M1** | `Uint8Array.fromBase64`, `fromHex`, `prototype.setFromBase64`, `setFromHex`, `toBase64`, `toHex`, with the options `alphabet`, `lastChunkHandling` and `omitPadding`. What fits is written even if there is an error behind it, as the specification says. | `third_party/boa_engine` (`builtins/typed_array/base64.rs`) | ✅ |
| **E176-M2** | `Iterator.zip` and `Iterator.zipKeyed` in the modes `shortest`, `longest` and `strict`. The iterators still open are closed from the last to the first by one function, `close_all`. | `builtins/iterable/iterator_helper/zip.rs`, `iterator_constructor.rs` | ✅ |
| **E176-M3** | `Iterator.prototype.join`. `take`, `drop` and `includes` throw a `RangeError` for a limit over 2^53 - 1. `return()` of a helper that never ran ends it before it closes the iterator under it. | `builtins/iterable/` | ✅ |

Tests: `crates/js/tests/boa_patches.rs`. The texts they want are those of Chrome 159.

## Measured

test262 (`3bdf15a6`, without `intl402`; strict and not), with the features the browser is built with:

| | Epic 175 | now |
|---|---|---|
| runs | 97,279 | 97,279 |
| pass | 95,136 | 95,488 |
| end or hang the process | 0 | 0 |

Nothing that passed fails. Of the 342 runs of the tests of the new functions, 4 fail: they need immutable buffers, which
are not here.

## Not done

- Symbols as keys of `WeakMap`, `WeakSet`, `WeakRef` and `FinalizationRegistry`: needs work in the garbage collector.
- Names of class fields with an escape in them, like `g\u0065t`: rare, and many branches of the parser.
