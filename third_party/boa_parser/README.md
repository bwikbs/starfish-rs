# boa_parser 0.22.0, patched

A copy of the published crate (Unlicense OR MIT, <https://github.com/boa-dev/boa>)
without its tests, used through `[patch.crates-io]` in the workspace's
`Cargo.toml`. The changes are marked `// starfish:`.

- `let a = 1` / `const a = 1` followed by a line that starts with `, b = 2` was
  a syntax error: the line break ended the declaration. Test:
  `crates/js/tests/boa_patches.rs`.
- Modules as minifiers write them (E147-M7): `export { a }` at the end of a file
  without a semicolon, `export default async () => {}`, `async` as the name of an
  import or as the last word of a file. Test: the same file.
- `Error::position` says where an error is (E154-M1).
- Speed only: a parenthesised expression is moved into its node, not copied
  (the cost doubled with each nesting level), and ASCII identifiers skip the
  Unicode tables.

When Boa is updated: run that test without the patch, and drop this directory
if it passes and the start of a page (`starfish render` of an empty one with a
script) is not slower.
