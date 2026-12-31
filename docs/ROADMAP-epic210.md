# Roadmap — Epic 210: scripts run while the page is parsed

| Milestone | What | Where | ✅ |
|---|---|---|---|
| **E210-M1** | A script sees the document as far as the parser is: `document.body` is `null` in the `<head>`, later elements and style sheets are not there. The parser still makes the whole tree at once. What follows the script that runs is taken out of the tree and put back step by step: before the next script, before the `async` ones, before `DOMContentLoaded`. Custom elements and mutation observers react as it comes, microtasks run before each script. It goes where the open element is by then, also out of the document; a script in there does not run. Pages without scripts pay nothing. | `stop_at`, `parse_rest`, `cut` in `js/src/dom/write.rs`; `observer::parsed`; `run_collected` in `js/src/lib.rs` | ✅ |
| **E210-M2** | Which scripts run: all JavaScript MIME types and no others, `language`, `for` and `event`. An empty script of the page runs when it gets text. `script.text` is the text of its own children. `document.write()` in the `load` and `error` handlers of a script writes after it. In an XML document `document.open()`, `write()` and `close()` throw. | `is_runnable_type`, `kind` in `collect.rs`; `script::scan`; `write::tell` | ✅ |
| **E210-M3** | A list of the tests of `html/semantics/scripting-1`, `html/webappapis/dynamic-markup-insertion` and `html/syntax` that no list had. | `tests/wpt/lists/testharness/html_scripting.res` | ✅ |

WPT: 26,676 of 28,340 → 27,243 of 28,904. 564 tests are on that were not: 421 in the new list, 143 that were switched off (most
pass since Epics 208 and 209). 3 that failed pass, none that passed fails. `css/cssom/HTMLLinkElement-load-event-002` is still a race.

## Not done

- What one `document.write()` writes after an external script is there before that script ran (`document-write/script_010`–`013`,
  `execution-timing/009`, `012`, `041`, `068`).
- Scripts do not wait for style sheets that load slowly, and timers do not run between two scripts of the parser
  (`script-text-modifications`).
- Elements the parser is to put into an element that a script moved to another document go there at once, and the scripts in them
  do not run.
- `moveBefore()` of text into an empty script runs it. Before this epic no empty script of the page ever ran.
- `document.write()` in the constructor or a reaction of a custom element does not throw
  (`custom-elements/throw-on-dynamic-markup-insertion-counter-*`).
- `<link rel=expect blocking=render>`, `Document.parseHTMLUnsafe()`, named access on `document`, scripts in SVG scripts,
  `javascript:` URLs in `src` of frames that scripts set.
