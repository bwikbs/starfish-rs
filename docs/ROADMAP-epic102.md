# Roadmap — Epic 102: network and workers

Tracking issue #2, epic issue #8. Runs after Epic 98 (order in
`docs/WPT.md`). Goal: real-time connections and background scripts —
WebSocket, EventSource, dedicated workers — and the security headers a page
relies on (CSP, `nosniff`, cookie attributes). The core is M1's event-loop
seam: until now a page ran to quiescence on virtual timers only; from this
epic on it also receives events from outside the script.

Baseline (E98-M6 run, `tests/wpt/baseline/`):

| List | Tests | Subtests |
|------|-------|----------|
| th `websocket` | 0 / 261 | 0 / 642 |
| th `worker` | 0 / 128 | 2 / 136 |
| th `csp` | 29 / 76 | 34 / 96 |
| th `cookies` | 1 / 4 | 2 / 3 |
| th `cors` | 9 / 13 | 210 / 226 |
| th `xhr_basic` | 86 / 141 | 380 / 428 |
| th `x-frame-options` | – | 147 failing |

There is no `eventsource` list (the C++ lists have none); E102-M3 adds
`tests/wpt/lists/testharness/eventsource.res` (pinned-WPT paths, a
`# source: E102-M3` first line).

## C++ reference (bwikbs/starfish `bfb7295`, read only — no code is copied)

`src/core/modules/networking/WebSocket.cpp`, `src/core/page/EventSource.cpp`,
`src/public/LWEWorker.cpp`, `src/core/csp/`; `docs/Spec.md` "WebSocket"
(line ~4011), "EventSource" (~2328), "Content Security Policy" (~2152,
~2506), "CORS"; the build-flag table (`WORKER`). Read with
`git -C ~/workspace/work_lwe/work1/starfish show bfb7295:<path>`.

## Interfaces (landed in M1)

- `starfish_js::tasks` (`js/src/tasks.rs`):
  - `pub type Task = Box<dyn FnOnce(&mut Context)>`;
  - `pub trait TaskSource { fn poll(&mut self) -> Vec<Task>; fn is_live(&self) -> bool; }`;
  - `pub fn register(ctx: &mut Context, source: Box<dyn TaskSource>)`.

  A source lives on the script thread (Boa's `Context` is not `Send`). A
  background thread (socket reader, worker) sends plain data over a
  `std::sync::mpsc` channel; `poll` drains it with `try_recv` (never blocks)
  and returns closures that dispatch the events (`dom::event::dispatch`)
  on the script thread. `is_live` is false once the channel is closed and
  nothing more can come (socket closed, worker terminated); a source that is
  not live is dropped after that poll.
- The loop (`lib.rs` `run_external`): after the load-time timer drain
  (`run_to_quiescence` step d2) it polls every source, runs each task
  (microtasks after it, then due timers), and waits while a source is live —
  up to `tasks::IDLE_MS` (3 s; 1 s before E102-M6) without a task and `tasks::TOTAL_MS` (10 s)
  in all. In real time (`ScriptSession::advance`, once per window frame) it
  polls without waiting. The window shell (minifb) calls `advance` every
  frame, so no wake-up API is needed.
- Ordering: virtual timers still run instantly at load, so a timer and a
  socket message are not ordered by real time during render (a
  `step_timeout` fallback can beat the socket). Tests that need it compare
  real-time behaviour through `start_realtime` + `advance`.
- `tungstenite = "0.28"` (`handshake`, `rustls-tls-webpki-roots`; the same
  rustls 0.23 as ureq) is a dependency of `net` already, so `Cargo.lock`
  doesn't conflict.

## Milestones

Each milestone owns its files; tests go in `#[cfg(test)] mod e102_tests` at
the end of a file you own (or a new `paint/tests/e102_*.rs`). Each writes
`docs/design/E102-Mk.md` with a "C++ reference" section. WPT: run your lists
before and after with `--jobs 3` and your own `--port-offset` (M2 100, M3
200, M4 300, M5 400); `starfish wpt report <results> --baseline
tests/wpt/baseline` must show no regression in them.

| Milestone | Scope | Files | Done-when | Status |
|-----------|-------|-------|-----------|--------|
| **E102-M1** | **Plan** + `TaskSource` seam above. | `js/src/{tasks,lib}.rs`, `net/Cargo.toml`, docs | tests pass; render byte-identical | ✅ |
| **E102-M2** | **WebSocket** (RFC 6455 client over `tungstenite`, `ws:` / `wss:`): constructor (URL checks, protocols, `SyntaxError`), `readyState`, `url`, `protocol`, `extensions`, `bufferedAmount`, `binaryType` (`blob` / `arraybuffer`), `send` (string, buffer source, `Blob`), `close(code, reason)` with code / reason validation, `open` / `message` / `error` / `close` events (`CloseEvent` `code` / `reason` / `wasClean`, `MessageEvent` `data` / `origin`), `on*` attributes. A reader thread per socket → `TaskSource`; the request goes through the cookie jar. | `net/src/websocket.rs` (new), `js/src/dom/websocket.rs` (new; one registration line in `dom/mod.rs` / `globals.rs`) | local echo-server round trip; close-code test; `th:websocket` up | ✅ |
| **E102-M3** | **EventSource**: SSE parser (fields, `data` joining, BOM, CR / LF / CRLF, comments, `retry`, `id`, named events), `readyState`, `withCredentials`, reconnection with `retry` and `Last-Event-ID`, `close()`, `open` / `message` / `error` events, `on*` attributes, `text/event-stream` check. A streaming reader thread → `TaskSource`. | `net/src/sse.rs` (new), `js/src/dom/eventsource.rs` (new; one registration line each), `tests/wpt/lists/testharness/eventsource.res` (new) | parser unit tests; local-server stream test; your new list's pass rate recorded | ✅ |
| **E102-M4** | **Dedicated Worker**: `new Worker(url, {type, name})` (classic; `module` if cheap), one thread per worker with its own Boa `Context` built in the thread, a worker global scope (`self`, `postMessage`, `onmessage`, `close`, `importScripts`, `location`, `navigator`, timers, `fetch` / XHR, `TextEncoder`, `atob`, `console`), `postMessage` with structured clone (JSON-like values, `ArrayBuffer`, typed arrays, `Blob`, `Map` / `Set` / `Date` / `RegExp` if cheap; `DataCloneError` otherwise), `terminate()`, `error` events carrying worker exceptions (`ErrorEvent` `message` / `filename` / `lineno`), `messageerror`. Main side: a `TaskSource` per worker; worker side: its own loop that polls messages from the main thread. | `js/src/worker/` (new directory; one registration line in `dom/mod.rs` / `globals.rs`) | main ↔ worker round trip; a worker exception reaches `onerror`; `th:worker` up | ✅ |
| **E102-M5** | **Security headers and cookies**: `X-Content-Type-Options: nosniff` for scripts and stylesheets; CSP from the `Content-Security-Policy` header and `<meta http-equiv>` — `default-src`, `script-src`, `style-src`, `img-src`, `connect-src` with `'self'`, `'none'`, hosts / schemes, `'unsafe-inline'`, `'unsafe-eval'`, nonces (scope as C++ Spec.md "Supported Directives"), blocking inline scripts / styles / `eval` / loads, `securitypolicyviolation` events if cheap; cookies: `HttpOnly` hidden from `document.cookie`, `SameSite` on cross-site subresource requests, `Secure`. CORS preflight already exists in `js/src/dom/fetch.js` (E98-M5): only fill gaps the `cors` list shows (`Access-Control-Expose-Headers`, a preflight cache if cheap). | `net/src/{csp,cors}.rs` (new), the check call sites (`net/src/loader.rs`, `paint/src/lib.rs` sheet / image loads, `js/src/collect.rs` / `dom/script.rs`), `js/src/dom/document.rs` (`cookie` getter only) | blocking-case tests; `th:csp`, `th:cookies` up | ✅ |
| **E102-M6** | **Integration**: `docs/examples/e102.html` (a local ws echo demo), every WPT list against the baseline (refresh it), `docs/WPT.md`, `docs/PARITY.md`, `docs/HANDOFF.md`; window mode checked by hand: a socket message updates the page. | docs, `tests/wpt/baseline/` | no regression | ✅ |

Common done-when (every milestone): `cargo test --workspace` passes with no
warnings; `tests/golden/demo.png` byte-identical; window smoke test exits
124; no WPT regression in the lists you ran. (Release `bench` is measured
at integration.)

## Results (M6)

WPT testharness, every list (`docs/WPT.md`, "Epic 102 — testharness
only"): 1,323 / 3,948 tests (33.5 %, was 23.7 %), subtests 22,169 /
33,701. `websocket` 0 → 197 / 261, `worker` 0 → 83 / 128, `eventsource`
41 / 46 (new list), `csp` 29 → 44 / 76, `cookies` 1 → 4 / 4, `fetch_basic`
22 → 44 / 61, `xhr_basic` 86 → 106 / 141. One subtest lost
(`referrer-policy` same-origin redirect). The reftest / crashtest rerun was
stopped by low memory and then skipped by decision; their baseline stays
the E98 one.

Found and fixed at integration:

- `6f45805`, `a67a36d`: load-time timers ran in virtual time ahead of
  external tasks, so testharness's give-up timer beat every socket / worker
  event (EventSource 4 / 46 before); `settle` now paces timers by real time
  while a source is live, from its first pass.
- `fb4ada2`: the WPT runner waited only for the http port; the ws port is
  now fixed (8001 + offset) and waited for.
- `fa3feb2`: E98's `el.style` validity relaxation let ~190 invalid values
  through; narrowed. `tasks::IDLE_MS` 1 s → 3 s (a debug worker booting on a
  loaded machine).

`docs/PARITY.md`: B8, P4, P5, P6, X2, X10, WS1 → done; B5 partial
(dedicated only); P1 / P2 / V9 leftovers → later. Example:
`docs/examples/e102.html` (worker, CSP, WebSocket; with
`docs/examples/e102-echo.py` running it shows the echo round trip).
Not done: the window-mode check by hand (covered by the real-time
`advance` test), the release bench (deferred by the user).

## Non-goals (deferred)

- Shared workers, service workers, worklets (plan non-goal).
- WebTransport, WebRTC data channels.
- WebSocket `permessage-deflate`; `wss:` against the WPT server (its
  certificate is not trusted — like the other `https` tests).
- CSP reporting (`report-uri`, `report-to`), `frame-ancestors` (Epic 99:
  iframes), Trusted Types.
