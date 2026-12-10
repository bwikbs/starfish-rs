# Roadmap — Epic 101: selection, clipboard, editing

Tracking issue #2, epic issue #7. Runs after Epic 99 (order in
`docs/WPT.md`). Goal: on top of the caret editing of text controls
(E83–E84), document text can be selected, copied and pasted, and
`contenteditable` elements can be typed into.

Baseline (`tests/wpt/baseline/`, testharness from E102-M6; `dom_basic` as
E99-M3 measured it):

| List | Tests | Subtests |
|------|-------|----------|
| th `html_textfieldselection` | 0 / 5 | 3 / 54 |
| th `dom_basic` | 83 / 179 | — |

New lists (pinned-WPT paths, first line `# source: E101-Mk`): E101-M2 adds
`tests/wpt/lists/testharness/selection_api.res` (`selection/` tests that
need no user gesture and are not in the existing `selection.res`); E101-M4
adds `tests/wpt/lists/testharness/editing_basic.res` (a small pick of
`editing/` and `input-events/` — not the generated `editing/run/` suites);
E101-M3 adds `clipboard_apis.res`.

## C++ reference (bwikbs/starfish `bfb7295`, read only — no code is copied)

`src/core/dom/Selection.cpp`, `src/core/dom/Range.cpp`,
`src/core/dom/KeyboardEvent.cpp`, `src/core/layout/FrameSelectBox.cpp`. Read
with `git -C ~/workspace/work_lwe/work1/starfish show bfb7295:<path>`.

## Design

One seam: **the selection is state of the `Document`**, like the
interaction state (E77), so the script side and the render see the same one
with no extra plumbing (`Page::sync` clones the session's document).

- `starfish_dom::Position { node, offset }` — a DOM boundary point (UTF-16
  offset in a `Text` node, child index elsewhere).
- `starfish_dom::DocSelection { anchor, focus }`;
  `Document::selection()` / `set_selection()` (bumps `mutation_version`
  when it changed), `Document::selected_ranges()` (the selected part of
  every text node, tree order) and `Document::selected_text()`. The points
  are not adjusted on tree changes: readers clamp (the two helpers do).
- `Page::selection()`, `Page::select(Option<DocSelection>)` (writes to the
  document scripts see), `Page::selected_text()`.
- `Page::position_at(page_xy) -> Option<Position>` and
  `Page::position_rect(Position) -> Option<Rect>` — signatures only in M1;
  E101-M2 fills them from the last render's layout.
- A caret in editable content is a collapsed `DocSelection` whose focus is
  inside an editing host (`contenteditable`); typing goes through the same
  `Page::insert_text` / `delete_backward` / `delete_forward` the text
  controls use.
- A text control's own selection (`selectionStart` / `selectionEnd`) is
  separate state, owned by E101-M3: `Document::text_selection(node)` /
  `set_text_selection` (a `TextSelection { start, end, backward }` per
  control, UTF-16 offsets), which the caret functions of `Page` and the
  script API both use (`docs/design/E101-M3.md`).

## Milestones

Each milestone owns its files; tests go in `#[cfg(test)] mod e101_tests` at
the end of a file you own (or a new `paint/tests/e101_*.rs` /
`js/tests/e101_*.rs`; shell tests in `cli/src/shell_tests.rs` `mod
e101_mK_tests`). Each writes `docs/design/E101-Mk.md` with a "C++
reference" section. `cli/src/shell.rs` is shared by all four: add `Doc`
trait methods with default bodies in one block of your own at the end of
the trait, `Shell` fields at the end of the struct, and keep the edits in
`Shell::frame` to short calls into functions of your own. WPT: run your
lists before and after with `--jobs 3` and your own `--port-offset` (M2
100, M3 200, M4 300, M5 400); `starfish wpt report <results> --baseline
tests/wpt/baseline` must show no regression in them.

| Milestone | Scope | Files | Done-when | Status |
|-----------|-------|-------|-----------|--------|
| **E101-M1** | **Plan** + the interfaces above. | `dom/src/lib.rs`, `paint/src/lib.rs` (seams), docs | builds; render byte-identical | ✅ |
| **E101-M2** | **Selection API and painting**: `getSelection()` / `document.getSelection()`, `Selection` (`anchorNode`…`focusOffset`, `isCollapsed`, `rangeCount`, `type`, `direction`, `getRangeAt`, `addRange`, `removeRange`, `removeAllRanges` / `empty`, `collapse` / `setPosition`, `collapseToStart` / `collapseToEnd`, `extend`, `setBaseAndExtent`, `selectAllChildren`, `modify` if cheap, `containsNode`, `deleteFromDocument`, `toString`) backed by `Document::selection` and the existing `Range` (which gets real mid-text offsets where the selection needs them); `selectionchange` on the document, `selectstart`; the highlight (`::selection` `color` / `background-color`, a default otherwise; `user-select: none` not selectable); `Page::position_at` / `position_rect`; in the window: drag selects, double click a word, triple click a block, Shift+click extends, click collapses / clears; a collapsed selection inside an editing host is shown as the caret (`PageInfo::caret`). | `js/src/dom/selection.rs` (new), `js/src/dom/range.rs`, `paint/src/selection.rs` (new), `paint/src/lib.rs` (`position_at` / `position_rect` bodies, highlight call site), `paint/src/display.rs` (text highlight only), `style` (`::selection`), `cli/src/shell.rs` (pointer calls) | shell mock test: a drag selects the expected text; pixel test: the highlight; `th:selection` (new) recorded | ✅ |
| **E101-M3** | **Clipboard and text-control selection**: `selectionStart` / `selectionEnd` / `selectionDirection`, `setSelectionRange`, `setRangeText`, `select()`, the `select` event; Shift+arrows / Shift+Home / End and Ctrl+A select in a text control, the selected part is painted and replaced by typing; in the window Ctrl+C / X / V (and Ctrl+A for the document) for text controls and the document selection; `copy` / `cut` / `paste` events with `clipboardData` (`DataTransfer` `getData` / `setData` of `text/plain`), `preventDefault` honoured; `navigator.clipboard.readText` / `writeText`. The system clipboard sits behind a small trait in `cli` (an in-memory one for tests and for when no system one is reachable). | `cli/src/clipboard.rs` (new), `js/src/dom/clipboard.rs` (new), `paint/src/lib.rs` (the caret functions: `move_caret`, `place_caret`, `insert_text`, `delete_*`, `caret_rect`), `paint/src/display.rs` (text-control selection only), `cli/src/shell.rs` + `window.rs` (Ctrl, keys) | event order and `preventDefault` tests; `th:html_textfieldselection` up; manual check steps in the commit message | ✅ |
| **E101-M4** | **`contenteditable`**: `contentEditable` / `isContentEditable` / `document.designMode`, an editing host is focusable; with a collapsed or ranged `DocSelection` inside a host: typing, Backspace / Delete (also over a range), Enter (a new block or `<br>`), arrows move the caret by character; `beforeinput` (cancelable) / `input` with `inputType` and `data`; `document.execCommand` (`insertText`, `delete`, `forwardDelete`, `insertParagraph`, `insertLineBreak`, `bold`, `italic`, `underline`, `selectAll`) and `queryCommandSupported` / `queryCommandState` for those. | `js/src/dom/editing.rs` (new), `dom/src/editing.rs` (new: the DOM edits both the host and scripts call), `paint/src/lib.rs` (the editing-host branch of `insert_text` / `delete_*` / `move_caret`, `focusable_ancestor`), `layout/src/inline.rs` (query functions only, if needed) | input → DOM tests (host side and `execCommand`); `th:editing_basic` (new) recorded | ✅ |
| **E101-M5** | **`<select>` popup and composition**: in the window a click (or Space / Enter / Alt+Down) on a drop-down `<select>` opens a list drawn by the shell over the page; pointer and Up / Down / Home / End / type-ahead move, Enter / click picks (fires `input` then `change`), Esc / click outside closes; `CompositionEvent` path: `compositionstart` / `compositionupdate` / `compositionend` with `data`, `input` events with `isComposing` and `insertCompositionText`, driven by `Input::composition` (the platform side fills it when it can; minifb gives committed text only). | `cli/src/popup.rs` (new), `cli/src/shell.rs` (popup / composition calls), `cli/src/window.rs`, `paint/src/lib.rs` (a `select_options` / `choose_option` pair only) | shell mock test: picking in the popup fires `change`; composition event order test; smoke 124 | ✅ |
| **E101-M6** | **Integration**: `docs/examples/e101.html`, WPT table, manual check steps in `docs/HANDOFF.md`, `docs/PARITY.md`. | docs | no regression | ✅ |

Order: M2, M3, M4 and M5 in parallel.

Common done-when (every milestone): `cargo test --workspace` passes with no
warnings; `tests/golden/demo.png` byte-identical; window smoke test exits
124; no WPT regression in the lists you ran. (Release `bench` is measured
at integration.)

## Results (M6)

M5, M4, M3 and M2 integrated on `main` in that order (`ae2be7a`,
`1489c7e`, `8cac3f4`, `37b4ec6`); 2,822 tests pass. The seam held: the
selection is `Document` state, so the pointer (M2), the clipboard keys (M3)
and the editing host (M4) met without plumbing — a shell test drives click
→ Ctrl+A → Ctrl+X → Ctrl+V in a `contenteditable` host. Differences from
the plan: the text-control selection is `Document` state too
(`TextSelection`, M3; `Page::caret` is gone); the `Clipboard` trait lives
in `starfish_js` (`navigator.clipboard` calls it) and the system clipboard
is reached by running `wl-copy` / `wl-paste`, `xclip` or `xsel`, with no
new crate; the popup's text is a tiny generated document rendered by the
engine. Added at integration: `select.value` / `selectedIndex` / `options`
/ `selectedOptions` and `option.selected` (they did not exist, so a pick in
the popup was invisible to scripts; `a51a24a`), Ctrl+A inside an editing
host selects the host, and the highlight covers the spaces between words.

WPT was not rerun at integration; the milestone runs are in `docs/WPT.md`
("Epic 101 — milestone runs only"): `html_textfieldselection` 0 → 9 / 11,
`selection` 0 → 11 / 51, `selection_api` 2 / 22 (new), `editing_basic`
5 / 22 (new, before `getSelection`), `dom_basic` 83 → 85 / 179. No
regression reported.

Known gaps: ranges are not live (boundary points are clamped when read);
the selected text is the DOM text (no line breaks between blocks, hidden
text included); no selection inside an `<iframe>`, in vertical text, and no
auto-scroll while dragging; every selection change (each pointer move of a
drag, each caret move in a text control) re-syncs and re-renders the page,
and the last layout tree is kept by `Page` — cost not measured on a large
page; the text-control highlight colour is fixed; selectedness is the
`selected` attribute (a drop-down never reports -1); editing tells blocks
by tag name, has no undo / lists / `insertHTML` and makes no
`MutationObserver` records; composition inserts text into text controls
only and no real IME drives it (minifb reports committed characters); the
popup uses default fonts and colours; clipboard events reach the top
document only; `document.createProcessingInstruction` is missing (28
`selection` tests). Not checked: a real window by hand (drag, Ctrl keys,
popup), a real system clipboard (no `xclip` / `xsel` / `wl-clipboard` on
this machine; a fake `xsel` script is the test), release bench. The
manual steps are in `docs/HANDOFF.md` §4.

Example: `docs/examples/e101.html` (+ `e101.png`).
