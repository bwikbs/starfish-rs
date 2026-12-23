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

- The internal methods of a proxy count for the recursion limit
  (`builtins/proxy/mod.rs`, `nested`): `Object.setPrototypeOf(p, p); p.x` ended the
  process. `for…in` on a proxy goes on with the prototypes of its target
  (`builtins/object/for_in_iterator.rs`). Test: the same file.

- `JsProxy::target` and `WeakJsObject` are new: for the lists of the DOM
  (`crates/js/src/dom/live.rs`).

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

When Boa is updated: run that test without the patch, and drop this directory
if it passes.
