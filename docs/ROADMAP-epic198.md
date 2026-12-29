# Roadmap — Epic 198: what was left of the DOM, XHR and fetch standards

Small differences that single tests showed. Some of them matter to pages: a `data:` URL without its padding did not load,
`JSON.parse` refused half of a surrogate pair, `XMLSerializer` wrote no namespaces, and a frame showed plain text as HTML.

| Milestone | What | Where | ✅ |
|---|---|---|---|
| **E198-M1** | Nodes of documents a script made know them (`ownerDocument`); `createHTMLDocument`, `document.implementation`; mutation records of `replaceChild`, `replaceChildren` and `normalize`; `insertAdjacentHTML` throws what it should; the options of `addEventListener` are read also without a listener. | `DomState::document_of` in `crates/js/src/dom/mod.rs`; `node.rs`, `members.rs`, `document.rs`, `event.rs`, `interfaces.js` | ✅ |
| **E198-M2** | A page or frame is read as the type its response says, else by its extension: XML by the XML parser, text, CSS, scripts and JSON as text. `document.contentType`. `fetch()` and XHR heed the `Referrer-Policy` header of the page or worker. | `document_type` in `crates/net/src/encoding.rs`; `parse_as` in `crates/html/src/lib.rs` | ✅ |
| **E198-M3** | `data:` URLs decode base64 forgivingly. XHR: the user and password of `open()`, `responseType` in a worker, the arguments of `setRequestHeader`. A 303 after a GET keeps the headers. | `crates/net/src/data.rs`, `xhr.js`, `crates/net/src/fetch.rs` | ✅ |
| **E198-M4** | `XMLSerializer` writes XML, with the namespaces declared where they are needed. `innerHTML` and the like are XML in a document of XML. | `crates/js/src/dom/xml.rs` | ✅ |
| **E198-M5** | `JSON.parse` takes lone surrogates. `createCDATASection`. | `third_party/boa_engine/src/builtins/json/mod.rs`; `DomState::cdata` | ✅ |

WPT: 14,829 of 16,572 → 14,968 of 16,675, no regressions: 36 tests more pass, and 103 that were switched off in the lists
as failing pass now and are in them again (many since earlier epics).

## Not done

- Unpaired surrogates in the DOM: its strings are UTF-8.
- A CDATA section that a parser reads is a plain text node; one that is cloned with what it is in becomes one.
- XHR: header names keep no case (the HTTP library writes them small); `Content-Encoding: deflate`; `Content-Encoding`
  is not told, as the library removes it.
- An image button sends `x=0&y=0`, wherever it was pressed.
- `:target` in a frame.
- Tests that are still switched off show what is next: `document.createRange()` of a document a script made starts in the
  page's, `Range.selectNode` takes a document, `compareDocumentPosition` between documents, `[*|attr]` and an unclosed
  `[attr="x"` in `querySelector`, `createDocumentType` checks no name.
- What is left in `url/` are cases of the `url` crate (opaque paths that end in spaces, drive letters, some IDNA).
