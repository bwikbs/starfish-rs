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
  definitions, the construction stack and a reaction queue for each element,
  which moves with the element to another frame. The Rust
  side finds the elements concerned: `record_childlist`, the attribute
  mutators, `cloneNode`, `importNode` and `adoptNode` report to it, and the
  queues run at the end of the operation. `Registry::elements` remembers where
  each custom element was, so a move is a disconnect, an adoption when the
  document changed, and a connect. A page without custom elements pays one
  check. Customized built-in elements (`extends`, `is`) work.
- **M3** (`attrs.js`): one `Attr` for each attribute and one `NamedNodeMap`
  for each element;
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

- **M8** (`dom/mod.rs`): a custom element keeps its class when it moves to the
  document of another frame. `on_this` and `on_arg` run a native of a node in
  the realm of the document the node is in; `FrameState::kept` keeps that realm
  when its frame is removed.
- **M9** (`attrs.js`, `members.rs`): a `NamedNodeMap` holds its `Attr`s as plain
  properties, so a loop over them costs no more than a loop over an array. They
  are made in Rust, and `record_attribute` brings the map of a changed element
  up to date.
- **M10** (`private.js`, `message.js`, `timer.rs`, `console.rs`): a message
  travels serialized: `write` runs in the realm of the sender, whose errors it
  throws, `read` in the realm of the receiver. What the shims know of a port, a
  stream or a custom element is in a private field, in records without a
  prototype. So no object of one realm is reachable from a page of another. The
  `console`, the timers and `performance` of a frame are its own, over the
  page's sink, queue and clock. A frame's timer is a task of its window, and
  does not run once the frame is gone.
- **M11** (`html.rs`): `NameIndex` keeps which nodes have a name that was asked
  for, over changes of the tree; `Document::renamed` lists the nodes whose `id`
  or `name` changed.
- **M12** (`net/src/http.rs`): `Redirect::Streamed` follows a 303 only.
- **M13** (`navigation.rs`): a traversal is a timer of the page, due in a
  millisecond.
- **M14**: a page that defined no custom element leaves before any copy or
  lookup for them, and one without frames before a node's realm is looked for.
  A single reaction runs without a queue. `window[name]` asks once.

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
| **E144-M8** | A custom element in another frame's document. | `js/src/dom/mod.rs`, `js/src/frames.rs` | `a_custom_element_moves_to_a_frame` | ✅ |
| **E144-M9** | Fast loops over `attributes` and `dataset`. | `js/src/dom/{attrs.js,members.rs}` | `a_loop_over_attributes_is_linear` | ✅ |
| **E144-M10** | Realms share no objects across origins. | `js/src/dom/{private,message,streams}.js`, `js/src/{frames,console}.rs` | `messages_between_origins_*` | ✅ |
| **E144-M11** | An index for `window[name]`. | `js/src/dom/html.rs`, `dom/src/lib.rs` | `a_global_name_is_not_looked_up_*` | ✅ |
| **E144-M12** | A streamed body is sent once. | `net/src/http.rs`, `js/src/dom/fetch.js` | `a_streamed_body_is_marked_*` | ✅ |
| **E144-M13** | Traversals and timers take turns. | `js/src/dom/navigation.rs` | `traversals_*` | ✅ |
| **E144-M14** | What a page does not use costs it nothing. | `js/src/dom/{custom_elements.rs,html.js}`, `js/src/frames.js` | timings against main | ✅ |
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
