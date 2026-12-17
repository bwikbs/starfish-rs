# boa_ast 0.21.1, patched

A copy of the published crate (Unlicense OR MIT, <https://github.com/boa-dev/boa>)
without its tests, used through `[patch.crates-io]` in the workspace's
`Cargo.toml`. The changes are marked `// starfish:`.

- `() => () => this` in a method gave the global object when the outer arrow
  function did not use `this` itself (`Scope::escape_this_in_enclosing_function_scope`).
  Boa 0.22.0 has the same bug. Test: `crates/js/tests/boa_patches.rs`.

When Boa is updated: run that test without the patch, and drop this directory
if it passes.
