# Roadmap — Epic 169: our scripts are compiled once

Much of the DOM is written in JavaScript (35 files, 786 KB). Each page and each frame parsed and compiled all of it:
74 of the 100 ms that a frame cost, and about as much of each navigation.

| Milestone | What | Where | ✅ |
|---|---|---|---|
| **E169-M1** | The scripts of the engine are compiled once for a thread; each realm gets a copy that has not run yet. | `third_party/boa_engine` (`Context::eval_shared`, `CodeBlock::fresh`), the `install` functions of `crates/js/src` | ✅ |

## How it works

- **`eval_shared(code)`** keeps the compiled code of a `&'static str` and never runs it. A realm runs a copy: its inline
  caches are its own, since one that has seen five shapes is off for good. The bytes, the source map and the text are shared.
- **Only while a realm is made** (`set_host_sources`): names are resolved in the scope of the realm, and a page may have
  a `let` of the same name later. A script that is evaluated then is compiled as before.
- A shared script must be an expression without declarations or tagged templates.

## Measured

Processor time, one process, old and new by turns:

| | before | after |
|---|---|---|
| the second and later loads of a small page | 100 ms | 27 ms |
| 60 empty frames | 5.9 s | 1.75 s |
| memory of a page with 30 frames | 465 MB | 334 MB |
| the first load; its memory | 90 ms; 47.0 MB | 90 ms; 48.7 MB |

## Not done

- What a frame still costs (29 ms, 9 MB; Chrome 1.5 ms) is making some thousands of functions and properties, spread evenly:
  a quarter is allocation, a quarter the collector. Less only comes of making them when they are first used.
- The first load of a process compiles everything as before.
