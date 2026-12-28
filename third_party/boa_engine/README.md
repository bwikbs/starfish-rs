# boa_engine 0.22.0, patched

A copy of the published crate (Unlicense OR MIT, <https://github.com/boa-dev/boa>)
without its tests and benches, used through `[patch.crates-io]` in the
workspace's `Cargo.toml`. The changes are marked `// starfish:`.

- A throw out of a called function that the caller catches left the callee's
  registers on the VM stack, and so did a function called from Rust (a
  `map` callback) that threw (`vm/mod.rs`, `handle_throw`): 50,000
  `try { f() } catch {}` in a loop, or a long page that keeps catching
  rejections, ended in "RuntimeLimitError: reached the maximum stack size".
  Test: `crates/js/tests/boa_patches.rs`.

- `sort` and `toSorted` of arrays and typed arrays panicked when the function
  given is not a total order (`builtins/array/mod.rs`,
  `sort_indexed_properties`): a merge sort takes any. Test: the same file.

- `Symbol.for` gave two symbols for one key when two threads asked for it at
  the same moment (`builtins/symbol/mod.rs`, `get_or_create_symbol`), so the
  realms of a page could differ in theirs. Test: the same file.

- `for…in` on a proxy goes on with the prototypes of its target
  (`builtins/object/for_in_iterator.rs`). Test: the same file.

- 10,000 calls deep, not 512, and 524,288 values on the stack of the VM, not 10,240
  (`vm/runtime_limits.rs`). RxJS gave up in silence when Angular nested it. Test: the
  same file.

- `JsProxy::target` and `WeakJsObject` are new: for the lists of the DOM
  (`crates/js/src/dom/live.rs`).

- Modules (`module/source.rs`, E147-M1). Linking and evaluation called themselves
  for each import, so a long chain of modules overflowed the native stack: they
  keep a list now, and so does what waits for a top-level `await`. A cycle in
  which one module fails to link panicked; a cycle with `await` counted what it
  waits for once for all its modules; a throw after an `await` was told to the
  wrong module; the promise of a module that runs already for another root never
  settled; each linked module left its registers on the VM stack. An export is
  found by an index, once for each module, and a chain of `export *` is gone
  through with a list as well. Tests: the same file.

- An error of parsing or linking has the file and the place that are wrong for its
  position, not the native function that parsed, when the source has a path; the message
  does not repeat the place (`error/mod.rs`, `in_file`; `Error::position` in
  `../boa_parser`; E154-M1). Test: `crates/js/tests/e147_modules.rs`.

- For a host that loads the graphs of modules itself: `Module::requests`,
  `loaded`, `set_loaded`; `Module::parse_with` and `Script::parse_with` take the
  host's data; `ModuleLoader::import_call` gets each `import()` first
  (`module/{mod,loader/mod}.rs`, `script.rs`, `vm/opcode/call/mod.rs`).

- No realm was ever freed: the root shape, which all realms share, kept the prototypes
  it was changed to, and each holds its realm. They are found by address
  (`object/shape/shared_shape/forward_transition.rs`). Test: the same file.

- An `ArrayBuffer` may be over memory of the host, with no copy, until it is detached:
  `JsArrayBuffer::lent` (`builtins/array_buffer/mod.rs`, E165-M2), for the memory of a
  WebAssembly instance. A buffer with a detach key keeps its bytes when `transfer()` is
  refused. Test: `crates/js/src/wasm/tests.rs`.

Speed (E150). The tests are in the same file:

- `+=`, templates and `concat` use `JsString::append` (`../boa_string`).
- Regular expressions (`builtins/regexp/mod.rs`): what was compiled is shared by
  source and flags; a loop of `exec` converts its input to UTF-16 once; a sticky one
  has a matcher that does not search on (`regress` has no such flag); `indices` are
  made for the flag `d` alone.
- `splice` and `unshift` of a plain array move the rest at once
  (`IndexedProperties::splice_dense`).
- `delete` for `Map`, `Set` and objects with more than 16 properties leaves an empty
  entry; all are moved up when half of them are empty (`OrderedMap::emptied`,
  `UniqueShape::remove_property`).

Wrong results, found by comparing random programs with another engine (E150):

- `a.length = n` took nothing away the second time in the same place: an inline cache
  wrote the number alone (`vm/opcode/set/property.rs`).
- An inline cache went on writing to a property that `defineProperty` or `freeze` made
  read-only (`UniqueShape::change_attributes_transition`).
- `delete o.b` gave the other properties the attributes they were made with
  (`SharedShape::rollback_before`).
- `a - (a = b)` read the new `a` twice (`compile_lhs_operand`); `x++` gave the text,
  not a number, for a text in `x`; `r = a ||= b` assigned to `a` (`compile_assign`).
- An iterator over a `Map` or `Set` that was cleared saw nothing that was added since
  (`OrderedMap::offset`).
- An inline cache did not notice that the prototype changed: `delete B.prototype.a`
  and `o.b()` called `c`, or ended the process. It keeps the shape of the prototype,
  and looks again at what was found before it takes it (`InlineCache::set`, `get`).
- A job that throws took all that waited behind it away (`SimpleJobExecutor`).
- `{ let a = (a = 1) }` did not throw; `new B()` with a parent class of `null` could
  not be caught; `split` and `replace` with the flag `v` cut surrogate pairs.
- A panic when a collection dropped an iterator while its `Map` or `Set` was
  borrowed, and an endless loop of `for_each_native` over an empty entry.

A page never ends the process, and can catch what goes wrong (E150-M9). The tests are in
the same file:

- "Too much recursion" is a `RangeError` a script can catch; it also comes of built-in
  functions, prototypes, proxies and bound functions that lead to one another without end
  (`vm::check_stack`).
- A call that did not begin leaves nothing on the stack of the VM, nor does the
  expression around it: `try { f(1, g()) } catch {}` in a loop filled it.
- `eval` in a static field; a `var` named as a parameter beside default values; a `const`
  that a `switch` skipped or that is assigned before it is there: a `ReferenceError`.
- `Error.captureStackTrace` and `Error.isError` (E154-M4), which sites call without a look
  whether they are there.
- `const { a: { b }, ...rest } = o` left `a` in `rest` (E157-M1).
- `/a\/b/.source` had the `\` twice; `split` with `/x|/u` cut characters; `intersection` and
  `isDisjointFrom` with a set-like that empties the set.
- `JsObject::stand_in` (E167-M1): an object that passes everything on to another, which may
  change (HTML's `WindowProxy`); `Realm::global_this` is public. Tests: `crates/js/tests/e99_frames.rs`.
- `stack` has the form of V8, with `Error.stackTraceLimit` and the second argument of
  `captureStackTrace`; scripts compiled after `Context::set_host_sources(true)` are not in it
  (E168-M1). The most common `TypeError`s and `ReferenceError`s have V8's messages (E168-M2).
- `Context::eval_shared` compiles a script of the host once for a thread (E169-M1).
- `Date.parse` reads what V8 reads: `builtins/date/parse.rs` is ours (E170-M3).
- `HostHooks::local_timezone_name`: `Date.prototype.toString` ends with it; the offset it writes is that
  of the time, not of the local time taken for one (E172-M3).
- Speed (E173): the environment holds its parent (no `EnvironmentNode`), and `with` is a kind of
  `DeclarativeEnvironment`; `ShapeId` in place of `WeakShape` in inline caches; `InlineCache::add` and
  `JsObject::can_add` for a property that is added; `JsObject::own_shape` for prototypes and
  namespaces. Compared with test262, before and after: no difference.
- What still ended or hung the process (E174): `Atomics` on a buffer that shrinks
  (`revalidate_atomic_access`); `continue` with the outer one of two labels
  (`bytecompiler/statement/continue.rs`); `next` of an array iterator within the `length` it reads;
  a variable of `eval` that other calls of the function took for theirs
  (`FunctionEnvironment::is_deleted_binding`); strings longer than those of V8, and lists as long
  as an object says it is (`String::check_length`).
- `using` and `await using` dispose of their values, with `DisposableStack`,
  `AsyncDisposableStack`, `SuppressedError`, `Iterator.prototype[Symbol.dispose]` and
  `[Symbol.asyncDispose]` of asynchronous iterators (`builtins/disposable.rs`,
  `bytecompiler/disposal.rs`, `vm/opcode/dispose.rs`; E175). Upstream only binds the names.
- No longer behind the feature `experimental`, as browsers have them (E175): `Array.fromAsync`,
  `ArrayBuffer.prototype.transfer`, `transferToFixedLength` and `detached`,
  `Iterator.prototype.includes`, `Atomics.pause`.
- `Uint8Array.fromBase64`, `fromHex`, `prototype.setFromBase64`, `setFromHex`, `toBase64` and
  `toHex` (`builtins/typed_array/base64.rs`); `Iterator.zip` and `zipKeyed`
  (`builtins/iterable/iterator_helper/zip.rs`); `Iterator.prototype.join`; a `RangeError` for a
  limit over 2^53 - 1 in `take`, `drop` and `includes`; an iterator helper that never ran has ended
  before `return()` closes what is under it (E176). Upstream does not have them.

When Boa is updated: run that test without the patch, and drop this directory
if it passes.
