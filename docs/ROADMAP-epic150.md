# Roadmap — Epic 150: speed of the script engine, errors of listeners

Runs beside Epics 145 to 149. Boa is slow where it goes through all that is
there for each small step: building HTML in a string, splitting it, taking a list
apart. Those loops made pages hang. And a page whose listeners throw was silent.

## Where it stands

Times are in milliseconds, of one case in a process with Boa alone, the shortest
of 1 to 5 rounds (the slow ones: once), before (`main` at 846a83537) and after. "x" is how much longer the
case takes with twice as much to do (2 is linear, 4 quadratic).

| Case | n | Before | x | After | x |
|---|---|---|---|---|---|
| `s += x` | 200,000 | 17,263 | 5.1 | 18 | 2.2 |
| HTML with `+=`, 5 a line | 20,000 | 294 | 4.5 | 12 | 1.9 |
| `indexOf(",", from)` over 1 MB | 1,000,000 | 12,532 | 3.9 | 28 | 2.0 |
| `split` of 1 MB, three times | 1,000,000 | 39,788 | 3.6 | 36 | 1.4 |
| `replaceAll` and `split` / `join` on 1 MB | 1,000,000 | 29,301 | 4.6 | 23 | 1.4 |
| `replace(/,/g, …)` on 1 MB | 1,000,000 | 6,445 | 4.4 | 166 | 1.8 |
| `matchAll`, 500 KB | 500,000 | 3,627 | 3.9 | 300 | 1.9 |
| a tokenizer with `/…/y`, 300 KB | 300,000 | 2,024 | 2.5 | 202 | 1.9 |
| `split(/[, ]/)`, 500 KB | 500,000 | 15,861 | 3.2 | 563 | 2.2 |
| `split`, `trim`, `join`, `replace`, 200 KB | 200,000 | 654 | 3.1 | 71 | 1.9 |
| a literal in a loop | 50,000 | 337 | 2.1 | 130 | 1.9 |
| escaping HTML, four `replace` each | 20,000 | 649 | 2.0 | 590 | 1.6 |
| `unshift` one by one | 20,000 | 28,039 | 3.8 | 14 | 4.0 |
| `splice` in the middle | 20,000 | 30,726 | 3.9 | 39 | 2.5 |
| `splice(0, 10)` until empty | 50,000 | 19,981 | 4.4 | 34 | 1.8 |
| sorted inserts | 10,000 | 4,232 | 4.0 | 30 | 2.1 |
| `Map`, `delete` in order | 100,000 | 15,160 | 4.8 | 59 | 2.0 |
| a `Map` of 1000 as a queue | 50,000 | 690 | 3.9 | 51 | 1.9 |
| `Set`, `delete` while iterating | 50,000 | 2,717 | 3.9 | 119 | 2.0 |
| `delete` of all keys of an object | 50,000 | 17,501 | 4.1 | 57 | 2.1 |
| an object with 100 keys that change | 50,000 | 1,563 | 2.0 | 53 | 2.1 |
| compiling a bundle with as many functions | 20,000 | 6,057 | 2.9 | 1,066 | 2.1 |
| `[...list, x]` in a loop | 2,000 | 1,013 | 4.0 | 1,143 | 3.3 |

What is linear takes as long as before, or up to 6 % longer. The shortest of 10 rounds that take turns, on
an idle machine: `JSON` of a text of 5 MB 118 → 125 ms, closures 142 → 150, `push`
147 → 154, `try` / `catch` 26.9 → 27.9, recursive calls 29.3 → 29.7. Of 6 rounds on
a busy one: `sort` 369 → 348, `Map` 324 → 331, `JSON` of 50,000 objects 1277 → 1241,
methods 506 → 447, a virtual DOM diff 406 → 376, typed arrays 270 → 267, a parser
with patterns 496 → 258.

A page with 100,000 of each (`docs/examples/e150.html`) needs 2.5 s of CPU time;
it was not done after 170 s before.

What each cause was:

| Cause | Where a page meets it |
|---|---|
| `s += x`, templates, `concat` copy `s` (M1) | HTML built in a string |
| `indexOf(x, from)` goes over what is before `from` (M1) | `split`, `replaceAll`, parsers |
| each `exec` converts all of the input, copies the matcher (M2) | `replace`, `matchAll`, tokenizers |
| a sticky pattern searches to the end of the input (M2) | tokenizers, `split(/x/)` |
| a literal is compiled each time it is evaluated (M2) | `/x/.test()` in a function |
| `splice`, `unshift` get and set each element that moves (M3) | lists, sorted inserts |
| `delete` of `Map`, `Set` and objects moves all that follow (M3) | caches, queues, dictionaries |
| each use of a name is compared with all bindings of a scope (M4) | bundles |
| a collection at 1.4 times what the last one left (M5) | pages with many objects |

## Design

- **M1** (`third_party/boa_string`, a new copy): `JsString::append`. The first
  `+=` on a string of 256 characters or more makes a buffer with half as much
  room behind it; the next one writes there and gives a second string over the
  same buffer. What a string covers never changes, and every string is still one
  piece of memory, so nothing else had to change (a rope would have to be made
  flat wherever a string is read).
- **M2** (`builtins/regexp/mod.rs`): compiled patterns are kept by source and
  flags (1000, then the cache starts anew). `regress` takes UTF-16 only: the last
  long Latin1 input is kept in that form. For the sticky flag, which `regress`
  does not have, the pattern becomes `(?:…)|([^])`: it ends at the first
  position, and the last group tells that there was no match. Patterns with a
  `\1` go the slow way.
- **M3**: `IndexedProperties::splice_dense` for arrays without holes, own
  properties or limits; all others go through the steps of the specification.
  `Map`, `Set` and objects with more than 16 properties leave an empty entry and
  move up when half of them are empty.
- **M4** (`third_party/boa_ast`): a map from name to binding in scopes with more
  than 16.
- **M5** (`third_party/boa_gc`, a new copy, for two numbers): 4 MB at first, then
  twice what is left. 26 % → 17 % of the time of a page with 10,000 elements and
  200,000 events; 14 % and 4 % less CPU time on two other pages. Memory: 3 MB
  more for a small page, up to a third more for one that makes many objects.
- **M6** (`crates/js`): the errors of listeners were kept for the event the host
  fires and dropped before the next one. `run_microtasks` takes them now, so an
  event of a script, a timer or the load reports them like a script does. A
  `MutationObserver` and `onabort` that throw report it, too, and `reportError`
  shows. Rejected promises without a handler were reported already.
- **M7**: random programs, run by Boa and by Node (6,000 of operations on
  collections, texts and patterns, 3,000 of scopes and control flow, 12,000
  expressions). Boa differed from Node in a quarter of the first kind before,
  in some 2 of 100 now. What was behind it is in `third_party/boa_engine/README.md`; pages
  meet these: `a.length = 0` took nothing away the second time in the same
  place; `now - (now = last)` was 0 for local variables; `r = a ||= {}` assigned
  to `a`; `x++` of a text gave the text.

- **M8**: an inline cache keeps the shape of the prototype a method was found on, and
  is asked only where that is still its shape: deleting a method made a call run
  another one, or ended the process. 1,499 random programs that change prototypes give
  what Node gives. A microtask that throws is reported and the others run
  (`run_jobs`); in a worker each error is told at once, with its line.

## Milestones

| # | What | Files | Check | Status |
|---|---|---|---|---|
| **E150-M1** | Append in place; search from the index. | `third_party/boa_string`, `boa_engine`: `value/operations.rs`, `vm/opcode/concat`, `builtins/string` | `boa_patches.rs` | ✅ |
| **E150-M2** | Shared matchers, one conversion of the input, sticky. | `boa_engine`: `builtins/regexp` | the same | ✅ |
| **E150-M3** | `splice`, `unshift`, `delete`. | `boa_engine`: `builtins/{array,map,set}`, `object/` | the same | ✅ |
| **E150-M4** | Names of a scope in a map. | `third_party/boa_ast` | the same | ✅ |
| **E150-M5** | When the collector runs. | `third_party/boa_gc` | time of pages | ✅ |
| **E150-M6** | Errors of listeners and observers. | `crates/js/src/{lib,dom/observer,dom/util}.rs` | `uncaught_errors_of_listeners_are_reported` | ✅ |
| **E150-M7** | Wrong results found with random programs. | `boa_engine`: `vm/opcode/set`, `bytecompiler`, `object/shape` | `boa_patches.rs` | ✅ |
| **E150-M8** | What the review found: `clear`, inline caches and prototypes, microtasks after a throw, errors of workers and of all observers. | `boa_engine`: `vm/inline_cache`, `job.rs`; `crates/js/src/{lib,worker/scope,dom/view}.rs` | `boa_patches.rs`, `microtasks_run_after_one_that_throws`, `all_errors_of_a_worker_are_told`, `errors_of_callbacks_of_another_origin_are_muted` | ✅ |
| **E150-M9** | Integration: every list, bench, HANDOFF. | docs | | |

## Left

- `array.shift()` moves the rest of the array (as fast as memory is copied): a
  queue of 100,000 that is emptied takes seconds. The storage would need room at
  its front.
- `s = x + s` copies `s` each time.
- `[...list, x]` in a loop is quadratic by nature, but each element costs 250 ns,
  since it goes through the iterator. A fast path must know that nobody changed
  the iterator of arrays.
- Calls, property access and arithmetic: the profiles are flat, no single cause
  stands out. Property keys are hashed at each lookup that no inline cache
  answers (7 % of most profiles).
- The collector goes over all live objects each time; only a second generation
  would change that.
- A function with 20,000 names still spends a quarter of its compile time in lists
  of names that are searched (`function_declaration_instantiation`).
- `(function () { const a = (a = 1) })()` throws a `TypeError`, not a
  `ReferenceError`; `for (a of list); let a` does not throw.
- Not fixed, rare: `sort` of a frozen array with one element throws; `JsStr == &str` compares UTF-16 text by the shorter length.
