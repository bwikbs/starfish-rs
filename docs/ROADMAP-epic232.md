# Epic 232: `moveBefore()`, documents of `DOMParser`, and the corners of the DOM

What was left of WPT's `dom` and `domparsing`. It started with 985 tests of `dom`, `domparsing`, `html/dom`, `html/infrastructure`, `html/webappapis` and `html/browsers` that were switched off; 242 of them passed by then.

## How

| | |
|---|---|
| M1 | Events: `window.event` and errors are those of the window the callback is from (`frames::home`), `webkitTransitionEnd` and the like, handlers of a `<body>` outside of the document. |
| M1 | Nodes: names with a `:` from `createElement()`, `createDocumentType()` and `createDocument()` check what they get, `compareDocumentPosition()` of trees apart, `isConnected` in any document, an `Attr` among children is an error, interface objects are not enumerable, a window has the methods of `EventTarget.prototype`. |
| M1 | Selectors of scripts go to the parser as they are (`starfish_css::parse_selectors`): brackets may be open at the end. `[viewBox]` finds elements that are not of HTML. `:target` is there from `DOMContentLoaded` on, in frames too. |
| M2 | `moveBefore()` is native (`Document::move_before`): what is moved keeps its transitions and animations, focus, open popovers, chosen options and frames. Custom elements have `connectedMoveCallback`. `slotchange` comes where a node was moved from. |
| M3 | A document of `DOMParser` has its own base URL, `compatMode` and style sheets, and no scripting (`<noscript>` has elements). |
| M3 | XML: the entities a document declares, with limits for how deep they are in each other and how long the text gets. `xmlns:=""` is an error. `XMLSerializer` makes prefixes as the standard has it. |

Taking out a focused element, or putting it somewhere else with `appendChild()`, takes the focus from it; before, it kept the focus when it was put back at once.

WPT: 31,544 of 33,139 → 31,854 of 33,445. What passes of the 985 was switched on. `continue-css-animation-left.html`, which Epic 231 lost, passes.

## Not done

- Two attributes of one name in different namespaces (`attributes.html`, `Element-setAttribute.html`, `Element-removeAttribute.html`): the DOM keeps attributes by name.
- Text with half of a surrogate pair (`CharacterData-surrogates.html`): text is UTF-8.
- `DeviceMotionEvent` and `DeviceOrientationEvent`: the engine has no such sensors and does not say so.
- CDATA sections of a parsed document are text. `ProcessingInstruction.sheet`. Entities in another file, and markup that starts in an entity and ends outside of it.
- `moveBefore()` of a `<source>` does not choose the image of its `<picture>` again, `nonce` is not hidden, and a script that blocks rendering does not do so after a move. Where a node was moved from is not known to an `onslotchange` handler, only to listeners.
- Scripts put in with an `<iframe>`, `<meta>` or `<style>` after them run before those take effect.
- Revoked proxies as callbacks, the incumbent global, `NodeFilter` of other windows.
- `NodeList-static-length-getter-tampered-*`: too slow.
- `innerHTML` of an XML document that cannot be written as XML does not throw.
- In an XHTML document, `[*|TiTlE]` with a namespace still finds `title`.
