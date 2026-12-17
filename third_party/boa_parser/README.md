# boa_parser 0.22.0, patched

A copy of the published crate (Unlicense OR MIT, <https://github.com/boa-dev/boa>)
without its tests, used through `[patch.crates-io]` in the workspace's
`Cargo.toml`. The changes are marked `// starfish:`.

- `let a = 1` / `const a = 1` followed by a line that starts with `, b = 2` was
  a syntax error: the line break ended the declaration. Test:
  `crates/js/tests/boa_patches.rs`.

When Boa is updated: run that test without the patch, and drop this directory
if it passes.
