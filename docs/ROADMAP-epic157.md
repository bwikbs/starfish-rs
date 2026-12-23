# Roadmap — Epic 157: what library apps ask for

Runs after Epic 156, whose way of working it goes on with: 24 small apps, each on a library many pages
have, took the same steps in Chrome and here. New are htmx, Alpine, Knockout, Mithril, Bootstrap,
styled-components, Lexical, Slate, CodeMirror 5, react-datepicker, Pikaday and TanStack Virtual.

## Milestones

| Milestone | What | Where | ✅ |
|---|---|---|---|
| **E157-M1** | `const { a: { b }, ...rest } = x`: `a` is not in `rest`. | `third_party/boa_engine` | ✅ |
| **E157-M2** | XPath 1.0: `document.evaluate()`, `createExpression()`, `XPathResult`, `XPathEvaluator`. | `js/src/dom/xpath.{rs,js}` | ✅ |
| **E157-M3** | XML documents: a `parsererror` document for what is not well-formed, `contentType`, `new Document()`, names checked as DOM says, namespaces kept by a clone or an import. | `html/src/xml.rs`, `js/src/dom/{parser,document,members}.rs` | ✅ |
| **E157-M4** | `getTargetRanges()` of `beforeinput`, `StaticRange`; `cloneContents()` and `extractContents()` take apart what is partly in the range. | `dom/src/editing.rs`, `js/src/dom/range.rs` | ✅ |
| **E157-M5** | Shift and the arrows select in an editing host, Up and Down go by lines in a `<textarea>`. | `dom/src/editing.rs`, `paint/src/lib.rs` | ✅ |
| **E157-M6** | What gets disabled, inert or invisible loses the focus. | `paint/src/lib.rs` | ✅ |
| **E157-M7** | Mouse and focus events have `which`, `view`, `relatedTarget` and whole pixels; `mouseenter` and `mouseleave` go to all that is entered or left; a click is a `PointerEvent`; nothing has the focus at `blur`. "Select all" goes from text to text. | `js/src/{lib.rs,dom/event.rs}`, `paint/src/lib.rs` | ✅ |
| **E157-M8** | A Range over preserved spaces has them where they are when elements are between them. | `layout/src/fragments.rs` | ✅ |

## How it works

- **XPath.** A parser makes a tree, `Eval` goes over the `Document` itself, and only the result becomes
  objects. In an HTML document a name without a prefix matches HTML elements without regard to case.
- **XML documents** are trees in the `Document` of the page, as `createHTMLDocument()` makes them;
  `DomState::xml_docs` knows which they are and their type.
- **Range contents.** `contents()` is the algorithm of DOM with a list of what is left to do in place of
  the recursion, for cloning and extracting.
- **Moves.** `Page::pointer_moved` and `Page::focus_moved` have both ends of a move, so they know the
  `relatedTarget` and which elements the pointer left and entered.

## Numbers

15 of the 24 apps are the same in every step, Slate, Knockout and htmx among them, which had stopped
working at one of the first. The WPT lists lost nothing: testdriver 435 → 448, testharness 2,154 → 2,160
tests, and XPath 29 of 32 (`docs/WPT.md`). Of all 455 files of `dom/` and `domparsing/`, 236 → 248 pass.
8,224 reftests that passed look the same.

## Not done

- `serif` and `sans-serif`, and text without a font, are DejaVu here and Liberation in Chrome: lines are
  a pixel higher (19 and 18), which is all that differs in the TanStack Virtual app.
- An app whose steps go by time differs in what one undo takes back (Quill, CodeMirror).
- CodeMirror 5 finds scrollbars that take no room, and hides its own in another way.
- Tiptap has the caret in the paragraph where Chrome has it in the text of it.
- `relatedTarget` in a frame with a script context of its own.
- `layerX`, `sourceCapabilities`, `fromElement` and `toElement`.
