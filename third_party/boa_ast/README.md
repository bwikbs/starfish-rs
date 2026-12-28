# boa_ast 0.22.0, patched

A copy of the published crate (Unlicense OR MIT, <https://github.com/boa-dev/boa>)
without its tests, used through `[patch.crates-io]` in the workspace's
`Cargo.toml`. The changes are marked `// starfish:`.

- `() => () => this` in a method gave the global object when the outer arrow
  function did not use `this` itself (`Scope::escape_this_in_enclosing_function_scope`).
  Test: `crates/js/tests/boa_patches.rs`.
- `let a; switch (x) { case y.some((a) => a): }` was a syntax error: parameters in a
  `case` counted as `var`s (`VarDeclaredNamesVisitor::visit_case`). Test: the same file.
- Functions inside of a strict function or a class are strict for the scopes, too
  (`BindingCollectorVisitor::strict`): one in a block hid the variable outside. Test:
  the same file.
- `stack.rs` (E150-M9): how much is left of the thread's stack, for the parser and the
  engine. What a page nests too deep is an error for it and does not end the process.
- The scopes of parameters with default values and of what a `class` evaluates in a
  static field are found (`scope_analyzer.rs`). Test: the same file.
- The names of `using` and `await using` have a place in the scope of a function, an `eval` and
  a script; `eval` tells the bindings it adds to a scope from the others
  (`Scope::set_added_by_eval`; E174). Test: the same file.
- `ForOfLoop::using`; the names of `using` in a loop are constants; `await using` and `for await`
  make a module asynchronous (E175). Test: the same file.
- Speed only: the bindings of a scope are found by name in a map when there are more
  than 16 (`Bindings`); each use of a name was compared with all of them, and a
  bundle has thousands in one function. Test: the same file.
- Speed only: a hoisted function declaration shares its body (`Rc`) instead of
  copying it.

When Boa is updated: run that test without the patch, and drop this directory
if it passes and the start of a page (`starfish render` of an empty one with a
script) is not slower.
