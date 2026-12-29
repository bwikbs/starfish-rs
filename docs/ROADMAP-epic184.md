# Roadmap — Epic 184: requests over the DevTools Protocol

A client was told of a page's document only, and could not change or stop any request.

| Milestone | What | Where | ✅ |
|---|---|---|---|
| **E184-M1** | `Network.requestWillBeSent`, `responseReceived`, `loadingFinished` and `loadingFailed` for every HTTP request of a page, with its type, headers, status and redirects, as it happens; `Network.getResponseBody` (the last 64 MB). | `crates/net/src/watch.rs`, `crates/cdp/src/traffic.rs` | ✅ |
| **E184-M2** | `Fetch.enable` with URL patterns and resource types; `continueRequest` with another URL, method, headers or body, `fulfillRequest`, `failRequest`. | `crates/cdp/src/traffic.rs` | ✅ |
| **E184-M3** | `Audits.enable`: Puppeteer of today does not connect without it. | `crates/cdp/src/page.rs` | ✅ |

Checked with `puppeteer-core` and `playwright-core` (not in the repository): blocking images, answering a script, adding a
header, redirects, reading a body.

## Not done

- Pausing at the response (`requestStage: "Response"` is refused) and authentication.
- While the client holds a request the page waits for, the server answers no other method. A handler that evaluates in the
  page before it lets the request go waits forever.
- `XMLHttpRequest` is reported as `Fetch`. WebSockets and `EventSource` are not reported.
- With two sessions that pause the requests of one page, only the first is asked.
- What a page asks for a second time comes from its cache and is not reported.
