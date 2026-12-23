# Roadmap — Epic 153: applications made with frameworks

Runs after Epics 114 (forms), 146 (speed of the DOM), 151 and 152. The engine passed many
tests of single features; nobody had used whole applications in it. This epic drives
TodoMVC in 24 versions and 12 small pages made with libraries by mouse and keyboard, step
by step, here and in Chrome, and compares the tree, the values, the focus and the selection
after each step.

## Milestones

| Milestone | What | Where | ✅ |
|---|---|---|---|
| **E153-M1, M2** | Lists of the DOM know their names; the browser's own scripts do not use what a page redefined; what is rendered is asked of the boxes. | `js/src/dom/{live.rs,html.js}` | ✅ |
| **E153-M3** | Keys as in browsers: `keypress`, a prevented key does nothing, Space and Enter on buttons, arrows in groups. A click on a label is one on its control. What is hidden loses the focus. | `engine/src/shell.rs`, `paint/src/lib.rs` | ✅ |
| **E153-M4** | A link to a fragment makes an entry of the history and fires `popstate` and `hashchange`. | `js/src/dom/navigation.rs`, `engine/src/shell.rs` | ✅ |
| **E153-M5** | Calls go 10,000 deep (they went 512). | `third_party/boa_engine/src/vm/runtime_limits.rs` | ✅ |
| **E153-M6** | A click that also changed the document restyles what it reaches, not all: 0.46 s → 0.04 s in a page of 6,000 elements. | `paint/src/mutation.rs`, `style/src/custom.rs` | ✅ |
| **E153-M7** | Rules after `:checked` follow a control whose state alone changed. | `style/src/restyle_mutation.rs` | ✅ |
| **E153-M8** | A style that is there is not written again; `autofocus`, labels and `closest()` in shadow trees. | `js/src/dom/{style,node}.rs`, `js/src/dom/html.js` | ✅ |
| **E153-M9** | Forms: a click on a text field submitted its form; now a button does, or Enter, at the form, with its `submitter`, if it is valid; reset buttons and forms of dialogs work. SVG that comes with `innerHTML` or a clone keeps `viewBox`. Editors hear of typing (`MutationObserver`, `selectionchange`, `charCode`); `Selection.modify()`; Home, End, Up and Down in editing hosts; the caret in empty lines. Up and Down in number fields. `DOMMatrix` of a transform. | `js/src/dom/{html,selection}.js`, `js/src/dom/observer.rs`, `dom/src/{lib,editing}.rs`, `layout/src/form.rs` | ✅ |

## Where it stands

| Application | Steps like Chrome |
|---|---|
| React, React + Redux, Vue, Svelte, jQuery, Backbone, plain ES5, ES6 + webpack | 26 of 26 each |
| the same eight in the big page of Speedometer | 26 of 26 each |
| Lit, web components | 25 of 25 each |
| Preact | 24 of 26, both versions |
| Angular | 22 of 26, both versions |
| Vue with its router, ProseMirror, D3, flatpickr | all (11, 18, 8, 7) |
| React Router with a form | 13 of 17 |
| Quill, Tiptap, CodeMirror | 5 of 14, 5 of 15, 3 of 14 |
| hello-pangea/dnd, SortableJS, react-select, Chart.js | 9 of 10, 1 of 3, 0 of 14, 3 of 7 |

After its first difference an application goes on from another state, so the last three
rows say little about how many causes there are.

Preact and Angular differ on purpose: Chrome fires `change` and `blur` at a focused field
that is removed. The standard and Firefox do not, nor does this engine.

WPT, 2,429 testharness files (events, focus, forms, history, CSSOM, selectors, DOM, shadow trees,
editing, SVG): none has fewer passes than before. Of the reftests that passed (8,224)
the picture of none changed.

## Not done

- The rest of the table's last three rows. Known: no `Intl` (Chart.js; Epic 154), the space between
  the inline boxes of a label is not hit as the label, `aria-*Elements`.
- A page with a shadow tree is styled as a whole after each change: 0.4 s a frame in the
  big Lit application. `restyle_interaction` and `restyle_mutation` give up when there is
  a shadow host; they need the scopes of shadow trees.
- No bubble tells what is wrong with an invalid field; it gets the focus.
- A script's `form.submit()` in a sandbox without `allow-forms` is not stopped.
