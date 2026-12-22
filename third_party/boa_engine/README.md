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

When Boa is updated: run that test without the patch, and drop this directory
if it passes.
