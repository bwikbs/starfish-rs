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

- Modules (`module/source.rs`, E147-M1). Linking and evaluation called themselves
  for each import, so a long chain of modules overflowed the native stack: they
  keep a list now, and so does what waits for a top-level `await`. A cycle in
  which one module fails to link panicked; a cycle with `await` counted what it
  waits for once for all its modules; a throw after an `await` was told to the
  wrong module; the promise of a module that runs already for another root never
  settled; each linked module left its registers on the VM stack. An export is
  found by an index, once for each module, and a chain of `export *` is gone
  through with a list as well. Tests: the same file.

- For a host that loads the graphs of modules itself: `Module::requests`,
  `loaded`, `set_loaded`; `Module::parse_with` and `Script::parse_with` take the
  host's data; `ModuleLoader::import_call` gets each `import()` first
  (`module/{mod,loader/mod}.rs`, `script.rs`, `vm/opcode/call/mod.rs`).

When Boa is updated: run that test without the patch, and drop this directory
if it passes.
