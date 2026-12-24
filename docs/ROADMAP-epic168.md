# Roadmap — Epic 168: errors say what browsers say

```js
try { u.foo() } catch (e) { report(e.stack) }
```

gave frames only, without `TypeError: …` before them, with the engine's own scripts at the end and in a form that no
library that reads stacks knows. The message was "not a callable function", with no word of what was called.

| Milestone | What | Where | ✅ |
|---|---|---|---|
| **E168-M1** | `error.stack` has the form of V8: `Name: message`, then `at name (url:line:column)`. `Error.stackTraceLimit` (10), the second argument of `Error.captureStackTrace`, `stack` of a `DOMException`, names of class methods. | `third_party/boa_engine` (`vm/shadow_stack.rs` `trace`, `builtins/error/mod.rs`), `js/src/dom/interfaces.js` | ✅ |
| **E168-M2** | The messages of the most common errors are V8's: reading or setting a property of `null` or `undefined`, calling or constructing what is no function, a `let` before its place, an assignment to a `const`. | `value/mod.rs` `nullish`, `vm/mod.rs` `not_callable`, `spanned_source_text.rs` `callee` | ✅ |

## How it works

- **Our own scripts** are compiled with `Context::set_host_sources(true)`; their functions are in no `stack`. A script
  that the page may not read keeps its mark (`#starfish-muted`) inside: the `stack` shows the URL only.
- **The limit** is read when the error is made, as in V8. The engine still keeps 50 frames for its own reports.
- **What was called** (`u.foo`) is read back from the source at the place of the call, only when the call fails: the
  compiled code is as before.

## Checked with

Chrome on the same pages: 31 ways to make an error (`stack`), 51 messages. Test: `stacks_and_messages_are_those_of_v8`
in `crates/js/tests/boa_patches.rs`.

Speed: `new Error('x')` 0.50 → 0.58 µs, 40 calls deep 0.76 → 0.82 µs; `throw 1` and property reads as before.

## Not done

- `new ` before a constructor, `Object.` or `Array.` before a method; the column of a call is that of its `(`, in V8
  that of the name.
- `Error.prepareStackTrace` (V8 only); `stack` is a getter of the prototype, not an own property.
- The first line has the name and message of now, not those the error was made with.
- Messages: what is called after a `)` or `]` is "(intermediate value)"; destructuring, `in`, `instanceof`, not iterable,
  callbacks that are no functions, and `JSON.parse` have Boa's.
