# Roadmap — Epic 127: `var()` substitution

Runs after Epic 126. `var()` was substituted only where it stood at the top
of a value: one inside a function (`rgb(0, var(--g), 0)`,
`linear-gradient(var(--stops))`) and one in `content` were left as they
were. A cycle was found by recursing 32 deep, so `var(--a, fallback)` over a
cycle failed instead of taking the fallback. `var(--\30)` looked for a
property named `--\30`. `--a: ;` was dropped. A value that did not resolve
or did not fit the property kept the value cascaded before it, where it
should be unset (invalid at computed-value time), and `var(--x, initial)`
was not `initial`. `css-variables` passed 60 of 86 reftests at
`edab6b692`.

## Where it stands

Measured at `edab6b692` (after Epic 126):

| Group | Fail | What is wrong |
|---|---|---|
| `variable-declaration-14`, `-53`…`-55`, `variable-reference-15` | 5 | an invalid result keeps the earlier `color: red` |
| `-19`, `-21`, `vars-background-shorthand-001`, `variable-reference-40` | 4 | `var()` inside a function |
| `-26`, `variable-reference-03` | 2 | `--a: ;` dropped |
| `-30`, `variable-reference-39` | 2 | cycle: no fallback |
| `-31`, `-32`, `variable-reference-21` | 3 | escaped names |
| `-23` | 1 | `--a: x !important !important` kept |
| `variable-reference-12`, generated content | 2 | `content: var(…)` |
| `wide-keyword-fallback-001` | 1 | `var(--x, initial)` |
| `-18`, `-19` (reference), `-32`, `-34`, `supports-58` | 6 | blocks in values, unclosed strings, `@supports (--: a)` |

## Design

- **M1** (`style/src/properties.rs`, `css/src/parser.rs`): substitution
  keeps a stack of the custom properties being resolved: a name on it is a
  cycle and fails that property, so the `var()` that named it takes its
  fallback. A `var()` name is read as the tokenizer reads it. A result past
  100,000 components fails (the exponential-blowup test). `--a: ;` is a
  value; a custom property with a stray `!` is invalid as others are.
- **M2**: a `var()` in a function's arguments is substituted and the
  function parsed again; a `var()` that gives a CSS-wide keyword acts as it.
- **M3** (`style/src/cascade.rs`): before a `var()` value applies, the
  property is reset to unset, so one that does not resolve or fit leaves it
  unset. `content` of a pseudo-element substitutes its `var()`s.

## Milestones

| # | What | Files | Check | Status |
|---|---|---|---|---|
| **E127-M1** | Plan; cycles, names, empty values, size bound, `!`. | `properties.rs`, `parser.rs` | `variable-declaration-*` | ✅ |
| **E127-M2** | `var()` in function arguments; CSS-wide keywords. | `properties.rs`, `cascade.rs` | `vars-background-shorthand-001` | ✅ |
| **E127-M3** | Unset when invalid at computed-value time; `content`. | `cascade.rs` | `variable-reference-*` | ✅ |
| **E127-M4** | Integration: every list against `tests/wpt/baseline/`; example; bench; HANDOFF. | docs | no loss | |
