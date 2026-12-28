# boa_string 0.22.0, patched

A copy of the published crate (Unlicense OR MIT, <https://github.com/boa-dev/boa>)
without its tests, used through `[patch.crates-io]` in the workspace's
`Cargo.toml`. The changes are marked `// starfish:`. All are for speed only.

- `JsString::append` (`vtable/append.rs`): `s += x` copied all of `s` each time. The
  first one on a string of 256 characters or more makes room behind it; the next
  writes there and shares the buffer. No character that a string covers is ever
  written again.
- `JsStr::index_of` starts where it is told to: it went over all that is before, so a
  loop of `indexOf`, `split` and `replaceAll` took a time that is quadratic.
- A slice of a slice holds the string itself, not a chain of slices.
- The names of `SuppressedError`, `DisposableStack` and `AsyncDisposableStack` (E175).
- `JsString::from(&[u16])` keeps ASCII text as Latin1.

Tests: `crates/js/tests/boa_patches.rs`.

When Boa is updated: run them without the patch, and drop this directory if they
pass.
