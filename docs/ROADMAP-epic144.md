# Roadmap — Epic 144: custom elements, attributes, streams, FormData, history

Beside Epics 139 to 143. A custom element ran no reaction queue and no
upgrade on insertion; `el.attributes` and `el.dataset` were copies made at
each access, so `el.dataset.newName = 'x'` did nothing; `outerHTML` could not
be set. There were no streams, a `FormData` turned a file into text, and every
`wss:` test failed in its TLS handshake.

## Where it stands

The failing testharness files of the area (`dom`, `custom-elements`, `fetch`,
`xhr`, `websockets`, `streams`, `html/webappapis`, `workers`, `webmessaging`,
`html/browsers`) at the baseline: 311, with 1036 subtests passed. Now 132 of
these files pass, and 1399 subtests. A file counts below for the cause that
needed the most; some needed two.

| Cause | Tests | Count |
|---|---|---|
| the client of `wss:` did not know the test CA (M1) | `websockets/*?wss` | 58 |
| no reaction queue, no upgrade on insertion, no `extends` (M2) | `custom-elements/reactions/*`, `define-customized-builtins`, `reaction-timing` | 12 |
| attributes and `dataset` as copies, no `outerHTML` setter (M3) | `NamedNodeMap`, `Attr`, `MutationObserver-attributes`, `domstringmap-supported-property-names` | 10 |
| no streams (M4) | `streams/*`, `response-stream-disturbed-2` to `-5`, `send-data-es-object` | 23 |
| files as text, no submitter (M5) | `xhr/formdata/{append,set,set-blob,foreach}`, `constructor-submitter` | 9 |
| named window properties by id only (M6) | `basics`, `changing`, `multi-match`, `prototype`, `window-prototype-chain` | 8 |
| `history.back()` needs an embedder (M7) | `history_back`, `combination_history_*`, `history_*_err` | 12 |

## Design

- **M1** (`net/src/websocket.rs`): `test_ca` trusts the CA of
  `STARFISH_WPT_CA` for the WPT hosts alone, as the HTTP loader does. After a
  close frame any end of the connection is clean: many TLS servers send no
  `close_notify`.
- **M2** (`custom_elements.js`, `custom_elements.rs`): the shim keeps the
  definitions, the construction stack and a reaction queue for each element (a
  hidden `__sf_ce`, which moves with the element to another frame). The Rust
  side finds the elements concerned: `record_childlist`, the attribute
  mutators, `cloneNode`, `importNode` and `adoptNode` report to it, and the
  queues run at the end of the operation. `Registry::elements` remembers where
  each custom element was, so a move is a disconnect, an adoption when the
  document changed, and a connect. A page without custom elements pays one
  check. Customized built-in elements (`extends`, `is`) work.
- **M3** (`attrs.js`): one `Attr` for each attribute and one `NamedNodeMap`
  for each element, read again when the document's version changed;
  `createAttribute`, `setAttributeNode`, …; `dataset` is a Proxy over the
  attributes. A mutation record names the attribute's namespace. The setter of
  `outerHTML`.
- **M4** (`streams.js`): the Streams standard but for BYOB readers, with
  `TextEncoderStream` and `TextDecoderStream`. Evaluated when a page first
  names one of its interfaces or asks for a `body`. A body stays a buffer until
  then; `Response` and `Request` take a stream, `clone()` tees one. A request
  with a streamed body always makes a CORS preflight, as Fetch asks.
  `postMessage` transfers a `ReadableStream` as a port its chunks go through.
- **M5** (`fetch.js`, `formdata.rs`): `FormData` keeps `File`s, takes a
  submitter, and multipart bodies are written and read as bytes.
- **M6** (`html.js`, `html.rs`): `window[name]` finds `embed`, `form`, `img`
  and `object` by name; several matches are an `HTMLCollection`.
- **M7** (`navigation.rs`): a page that runs to its end without an embedder
  goes between its own `pushState` entries by itself, in a task. In the shell
  the embedder does, as before. `pushState` clones its state and throws the
  right `DOMException`s.

## Milestones

| # | What | Files | Check | Status |
|---|---|---|---|---|
| **E144-M1** | The test CA for `wss:`; clean closes. | `net/src/websocket.rs`, `net/src/http.rs` | `websockets/*?wss` | ✅ |
| **E144-M2** | Custom element reactions, upgrades, customized built-ins. | `js/src/dom/custom_elements.{js,rs}` | `custom-elements` | ✅ |
| **E144-M3** | Live attributes and `dataset`; `outerHTML`. | `js/src/dom/{attrs.js,members.rs,node.rs}` | `reactions/NamedNodeMap`, `MutationObserver-attributes` | ✅ |
| **E144-M4** | Streams; bodies as streams; transfer. | `js/src/dom/{streams,fetch,message}.js` | `streams`, `response-stream-disturbed-*` | ✅ |
| **E144-M5** | `FormData` with files and a submitter. | `js/src/dom/{fetch.js,formdata.rs}` | `xhr/formdata` | ✅ |
| **E144-M6** | Named properties of the window. | `js/src/dom/html.{js,rs}` | `named-access-on-the-window-object` | ✅ |
| **E144-M7** | `history.back()` without an embedder; `pushState` errors. | `js/src/dom/navigation.rs` | `the-history-interface` | ✅ |
| | | | | |

## Left

- `document.write()` of text that leaves a tag open, and elements the parser
  constructs while it runs: the document is parsed before its scripts run, so
  this needs a parser that stops at a script (`document-write/*`,
  `parser-constructs-custom-element-synchronously`).
- `SharedWorker`, and ports or streams sent to a worker: the objects live on
  one thread (`constructors/SharedWorker`, `Worker-messageport`,
  `transferable/worker`).
- Tests with several browsing contexts: `window.open`, named targets, frames
  other than `<iframe>`, a `WindowProxy` that outlives a navigation
  (`choose-*`, `name-attribute`, `window-parent-null`, `per-document`).
- `window[0]` is inherited, not an own property of the window
  (`window-indexed-properties*`): the global object is Boa's.
- `X-Content-Type-Options: nosniff` is not checked for style sheets and
  workers (`fetch/nosniff`).
- `document.contentType` of frames that show an image, CSS or XML; tag names
  and `createCDATASection` in an XHTML document.
- Text nodes hold UTF-8, so half a surrogate pair is lost
  (`CharacterData-surrogates`).
- XHR details: competing user names, `gzip` and `deflate` bodies,
  `responseType` rules in a worker.
- The coordinates of an image button in a `FormData` are 0.
- `:defined` is not a known selector.
