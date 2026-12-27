# Roadmap — Epic 175: `using`

A script that finds `Symbol.dispose` takes it that `using x = …` cleans up. Epic 174 left it binding the name and nothing
more. Chrome has all of this since version 134.

| Milestone | What | Where | ✅ |
|---|---|---|---|
| **E175-M1** | `using` in blocks, functions, modules, `static {}` and the heads of `for` and `for…of`: a hidden `try` with a `finally` that calls `[Symbol.dispose]()`, from the last to the first, also after `return`, `break`, `continue`, a throw and the `return()` of a generator. An error on top of an error is a `SuppressedError`. | `third_party/boa_engine` (`bytecompiler/disposal.rs`, `vm/opcode/dispose.rs`), `boa_parser`, `boa_ast` | ✅ |
| **E175-M2** | `await using`, `for (await using x of …)`, `DisposableStack`, `AsyncDisposableStack`, `[Symbol.dispose]` and `[Symbol.asyncDispose]` of iterators. All go through one function, `DisposeCapability::dispose`. | `builtins/disposable.rs` | ✅ |
| **E175-M3** | `Array.fromAsync`, `ArrayBuffer.prototype.transfer`, `transferToFixedLength` and `detached`, `Iterator.prototype.includes`, `Atomics.pause`: Boa had them behind `experimental`. That feature stays off: `Promise.allKeyed` is in it, which Chrome does not have. | `builtins/` | ✅ |
| **E175-M4** | A call `using(…)` at the start of a line was taken for a declaration, and the whole script was a syntax error. | `boa_parser` (`Cursor::peek_on_line`) | ✅ |

Tests: `crates/js/tests/boa_patches.rs`.

## Measured

test262 (`3bdf15a6`, without `intl402`; strict and not), with the features the browser is built with. "Before" is the run of
Epic 173, so the difference has the 33 runs of Epic 174 in it:

| | before | after |
|---|---|---|
| runs | 97,250 | 97,279 |
| pass | 93,954 | 95,136 |
| end or hang the process | 29 | 0 |

Nothing that passed fails. The 957 runs of the tests of explicit resource management pass.

## Not done

- `for (using x = …; …; …)` disposes once, when the loop ends, as the specification says. V8 (Node 24) does it after each
  turn as well.
- `eval('4; { let a = f(); }')` is `undefined`, not 4: a call in a block loses the completion value. As before, with `let` too.
- No object of the DOM has `[Symbol.dispose]`.
