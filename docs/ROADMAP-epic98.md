# Roadmap — Epic 98: encodings, binary data, Fetch

Tracking issue #2, epic issue #4. Runs after Epic 107 (order in
`docs/WPT.md`). Goal: pages that are not UTF-8 (EUC-KR, Shift_JIS,
windows-1252) read correctly, and scripts that handle binary data work —
`TextEncoder` / `TextDecoder`, `atob` / `btoa`, `Blob` / `File` /
`FileReader`, `blob:` URLs, and a complete Fetch (`Headers`, `Request`,
`Response`, bodies, `AbortSignal`) with XHR `responseType`.

Baseline (E107 run, `tests/wpt/results/` → refreshed `tests/wpt/baseline/`
at E107-M7):

| List | Tests | Subtests |
|------|-------|----------|
| th `fetch_basic` | 0 / 61 | 75 / 538 |
| th `xhr_basic` | 20 / 141 | 92 / 416 |
| th `cors` | 1 / 13 | 17 / 226 |
| th `fileAPI` | 0 / 6 | 0 / 11 |
| th `url` | 3 / 11 | 23 / 30 |
| crash `FileAPI`, `fetch` | 1 / 1, 2 / 3 | – |

There is no testharness list for `encoding/` (the C++ lists have none);
E98-M3 adds `tests/wpt/lists/testharness/encoding_api.res` (pinned-WPT
paths, a `# source: E98-M3` first line).

## C++ reference (bwikbs/starfish `bfb7295`, read only — no code is copied)

`src/core/util/TextDecoder.cpp`, `src/core/fileapi/`, `src/core/fetch/`;
`docs/Spec.md` "Encoding", "Blob", "Fetch API", "CORS". Read with
`git -C ~/workspace/work_lwe/work1/starfish show bfb7295:<path>`.

## Interfaces (landed in M1)

- `starfish_net::decode_html(bytes, content_type) -> (String, &'static str)`
  and `decode_subresource(bytes, content_type, fallback) -> String`
  (`net/src/encoding.rs`, UTF-8 stubs). E98-M2 implements them and switches
  the `from_utf8_lossy` call sites to them.
- `encoding_rs = "0.8"` is a dependency of `net` and `js` already (so
  `Cargo.lock` doesn't conflict between M2 and M3).
- `js/src/dom/blob.rs`: `BlobData { bytes: Rc<[u8]>, mime: String }`; the
  `Blob` class (constructor from strings / buffer sources / blobs, `size`,
  `type`), registered globally; helpers `new_blob(data, ctx)`,
  `blob_data(&JsValue) -> Option<BlobData>`,
  `array_buffer(&[u8], ctx) -> JsObject`,
  `bytes_of(&JsValue, ctx) -> Option<Vec<u8>>` (buffer sources and blobs).

## Milestones

Each milestone owns its files; tests go in `#[cfg(test)] mod e98_tests` at
the end of a file you own. Each writes `docs/design/E98-Mk.md` with a "C++
reference" section. WPT: run your lists before and after with `--jobs 3`
and your own `--port-offset` (M2 100, M3 200, M4 300, M5 400); `starfish
wpt report <results> --baseline tests/wpt/baseline` must show no
regression in them.

| Milestone | Scope | Files | Done-when | Status |
|-----------|-------|-------|-----------|--------|
| **E98-M1** | **Plan** + interfaces above. | `net/src/{encoding,lib}.rs`, `js/src/dom/{blob,mod}.rs`, `Cargo.toml`s, docs | builds; Blob tested | ✅ |
| **E98-M2** | **Document encoding**: `decode_html` (BOM → Content-Type `charset` → `<meta charset>` / `http-equiv` prescan of 1,024 bytes → windows-1252, HTML §13.2.3; `file:` documents get the same prescan) and `decode_subresource` (CSS `@charset`, `<link charset>`, `<script charset>`, the document's encoding as fallback); switch the callers (`paint/src/lib.rs` document + sheets, `cli/src/main.rs`, `js/src/collect.rs`, `js/src/dom/script.rs`); `document.characterSet` / `charset` / `inputEncoding` (store the name on the `Document`). | `net/src/encoding.rs`, the call sites listed, `dom/src/lib.rs` (one field), `js/src/dom/document.rs` (the getters) | render tests for EUC-KR, Shift_JIS, windows-1252, BOM-wins; UTF-8 pages byte-identical (golden, `docs/examples`, real-site copies) | ✅ |
| **E98-M3** | **`TextEncoder` / `TextDecoder`** (labels, `fatal`, `ignoreBOM`, `stream`, `encodeInto`) and **`atob` / `btoa`** (forgiving base64, `InvalidCharacterError`). | `js/src/dom/encoding.rs` (new; register in `dom/mod.rs` / `globals.rs` with one line each), `tests/wpt/lists/testharness/encoding_api.res` (new) | your new list's pass rate recorded; unit tests | ✅ |
| **E98-M4** | **Blob / File / FileReader / blob: URLs**: `Blob.slice` / `text()` / `arrayBuffer()` / `bytes()` / `stream()` if cheap, `File` (name, lastModified), `FileReader` (all `readAs*`, events, `result`, `abort`), `URL.createObjectURL` / `revokeObjectURL`, `blob:` fetched by the page loader (images, scripts, stylesheets, `fetch`, XHR) through a blob-URL store shared by `js` and `net`, `<input type=file>.files` (empty `FileList`). | `js/src/dom/blob.rs`, `js/src/dom/url.rs`, `net/src/router.rs` (+ a new `net` file for the store) | blob-URL image render test; `th:fileAPI` and `crash:FileAPI` up / not lower | ✅ |
| **E98-M5** | **Fetch complete**: `Headers` (guard, sort, combine), `Request` / `Response` (constructors, `clone`, `ok`, `status`, `redirected`, `type`, `url`, `Response.error` / `json` / `redirect`), the `Body` mixin (`text` / `json` / `arrayBuffer` / `blob` / `formData` / `bytes`, `bodyUsed`), request bodies (string, buffer source, `Blob`, `FormData`, `URLSearchParams`), `fetch(Request)`, `AbortSignal` (`abort` with reason, `AbortSignal.abort()` / `timeout()`), XHR `responseType` (`arraybuffer`, `blob`, `json`, `document` if cheap) / `response` / `overrideMimeType` / request bodies, a simple same-origin / CORS check (opaque / `cors` response types, `Access-Control-Allow-Origin`). | `js/src/dom/{fetch,xhr,util,formdata}.rs` | `th:fetch_basic`, `th:xhr_basic`, `th:cors` up; tested | ✅ |
| **E98-M6** | **Integration**: legacy-encoded real-site copy checked, `docs/examples/e98.html`, every WPT list against the baseline (refresh it), `docs/WPT.md`, `docs/PARITY.md`, `docs/HANDOFF.md`. | docs, `tests/wpt/baseline/` | no regression | ✅ |

Common done-when (every milestone): `cargo test --workspace` passes with no
warnings; `tests/golden/demo.png` byte-identical; window smoke test exits
124; no WPT regression in the lists you ran. (Release `bench` is measured
at integration.)

## Results (M6)

WPT, all 315 + 1 lists against the E107 baseline (`docs/WPT.md`, "Epic 98:
what moved"): 7,024 / 14,289 tests pass (49.2 %, was 48.2 %); testharness
924 / 3,902 (subtests 20,012 / 27,556), reftest 4,684 / 8,951, crashtest
1,416 / 1,436. No engine panics. 125 tests moved to pass: `xhr_basic`
20 → 86, `fetch_basic` 0 → 22, `cors` 1 → 9, `fileAPI` 0 → 3, `dom_abort`
0 → 1; the new `encoding_api` list passes 18 / 23.

Found and fixed at integration (`7543569`):

- `fetch` / XHR ignored `<meta name=referrer>`, so `referrer-policy` tests
  that passed while no `Referer` was sent failed; the shim now reads the
  document policy.
- `declaration_valid` (E107-M7) rejected valid values the cascade doesn't
  apply (`fit-content`, `inline-end`, `calc()`, strings, `wrap-reverse`);
  they are now undecided and kept by `el.style`.
- `fetch` / XHR went through the HTTP loader only; `RouterLoader::request`
  now routes them (`f3e710a`), so `blob:` / `data:` / `file:` work.

Still failing that passed before (documented in `docs/WPT.md`): 16
`referrer-policy` subtests (cross-origin redirect referrers, server-dropped
same-origin redirects, a meta changed after parsing), `letter-spacing`
percentages in `el.style`, an untrusted abort event, a redirected nonce
script (timeout), `letter-spacing-trim-start-002`, and the grid crashtest
that times out under load with the E107 binary too.

`docs/PARITY.md`: E1, A6, X1, X3, X5, X6, X8 → done; P1, P2 → partial
(E102); leftovers (D3 `write`, P7 header / mixed content, X9 streams, X21
`requestIdleCallback`) → `later`. Example page: `docs/examples/e98.html`
(EUC-KR). Skipped: the legacy-encoded real-site copy (none is in the repo)
and the release bench (deferred by the user).

## Non-goals (deferred)

- Streams beyond what `Blob.stream()` / `Response.body` need cheaply;
  `ReadableStream` piping (later).
- Service workers, `navigator.sendBeacon`, `keepalive`.
- Full CORS preflight with credentials modes beyond the simple check.
- HTTPS test URLs (WPT certificate trust).
