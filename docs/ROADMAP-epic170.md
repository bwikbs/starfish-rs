# Roadmap — Epic 170: found on forty sites

Forty public sites were opened here and in Chrome, and the errors that only we had were followed to their cause.

| Milestone | What | Where | ✅ |
|---|---|---|---|
| **E170-M1** | A page (also one in a frame) is asked for as one (`Accept: text/html,…`), and what the server says with an error status is shown when it has a body. | `ResourceLoader::document` in `crates/net/src/loader.rs`, `http.rs` | ✅ |
| **E170-M2** | `document.write()`: an external script that was written holds the written scripts after it; what was written before stays the same nodes, with what scripts did to them. | `crates/js/src/dom/write.rs` | ✅ |
| **E170-M3** | `Date.parse` reads what V8 reads. | `third_party/boa_engine/src/builtins/date/parse.rs` | ✅ |
| **E170-M4** | The answer to `HEAD`, and one with the status 204 or 304, has no body to unpack, whatever its `Content-Encoding`. | `crates/net/src/http.rs` | ✅ |

## What the sites had

- **crates.io** was blank: it answers 404 to who does not ask for HTML. (Then `Invalid time value`, by M3.)
- **aljazeera, chosun, techcrunch**: `osdlfm is not defined` in each frame of an advertisement (M2).
- **theverge** has dates such as `2026-12-24T10:00:00+0000` (M3). React still makes the page again: that is `Intl` (Epic 171, "Not done").
  (The pull request said "142 errors → 8". That was wrong: the 8 left out about 120 warnings on `indexedDB`.)
- **kubernetes.io**: its search thought that Google was blocked, as `fetch(…, { method: 'HEAD' })` failed (M4).

## Compared with Chrome

- 12,000 strings put together at random from pieces of dates (2,261 of them dates to Chrome): `Date.parse` gives the same for all.
- Seven opened documents and one that loads, with scripts written in pieces, defer, async, not found, and removed by themselves:
  the scripts run in the same order in all.

## Not done

- `readyState` right after `close()` is `loading` here; in Chrome it is `complete` when nothing is awaited.
- `open()` … `close()` without a script: `load` comes always here. In Chrome it does not in some cases.
- A script written into the `<head>` after a node that began the `<body>` stays in the head.
- A frame and an image or script of one page with the same URL share the answer that came first.
- `indexedDB` is off by default (theverge, spotify ask for it).
- wired: `Cannot read properties of null (reading 'tagName')` in evaluated code of a tag manager; techcrunch: Turnstile.
- `Intl.DateTimeFormat`: `dayPeriod` alone gives AM or PM; numeric dates with `era` in Korean and German.
