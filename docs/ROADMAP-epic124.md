# Roadmap — Epic 124: Web Storage

Runs after Epic 123. `localStorage` / `sessionStorage` were plain objects
with five methods (E8-M3): no `Storage` interface, no named properties
(`localStorage.foo = 'x'`, `delete localStorage.foo`, `'foo' in
localStorage`), no quota, no `storage` events, and each frame had a store
of its own. `webstorage` passed 4 of 34 testharness files at `7be8583a9`.

## Where it stands

Measured at `7be8583a9` (after Epic 123):

| Group | Fail | What is wrong |
|---|---|---|
| `storage_*` | 8 | no `Storage`; no named getter / setter / deleter |
| `*_quotaexceedederr`, `*_quota_independent_*` | 4 | no quota: the fill loop never ends |
| `event_*` | 17 | no `storage` events; frames do not share a store; `initStorageEvent` |

## Design

- **M1** (`html.js`): `Storage` and its members over the realm's two Rust
  stores; each window's `localStorage` is a proxy, a legacy platform object
  with a named getter, setter and deleter (WebIDL §3.9: a key is a
  property unless the prototype has the name). `setItem` past 5 MiB throws
  `QuotaExceededError` (now its own interface).
- **M2**: the stores of an origin are shared by the same-origin windows of
  the page (a registry on the top window); a change queues a `storage`
  event at each other window; `initStorageEvent`; setting an iframe's
  `src` navigates it also to the URL it shows.

## Milestones

| # | What | Files | Check | Status |
|---|---|---|---|---|
| **E124-M1** | Plan; `Storage`, named properties, quota. | `js/src/dom/html.js`, `html.rs`, `storage.rs`, `globals.rs` | `storage_*` | ✅ |
| **E124-M2** | Shared stores, `storage` events, `initStorageEvent`; `iframe.src` set again. | `html.js`, `frames.rs`, `frames.js` | `event_*` | ✅ |
| **E124-M3** | Integration: every list against `tests/wpt/baseline/`; example; bench; HANDOFF. | docs | no loss | ✅ |

## Results (M3)

Every list against `tests/wpt/baseline/` (2026-12-22): no loss.
`webstorage` 4 → 34 / 34 (subtests 32 → 89), `html_iframe` 37 → 39 / 102.
Bench the same (`docs/BENCH.md`); golden unchanged; example
`docs/examples/e124.html`.

## Found and fixed during the epic

- `html.js` runs before a realm has its `top`: the registry of windows is
  looked up at the first microtask, so a frame that never touches a store
  still hears its events.
- An iframe given the same `src` again did not load again (a known
  `shortcut:`); the `localStorage` half of the event tests reloads it.
- The window of a frame that navigated away stayed in the registry and
  heard the events twice.

## Left

- `setAttribute('src', same)` does not reload (`shortcut:` in `frames.js`).
- The quota counts UTF-8 bytes, not UTF-16 code units.
- Stores live for one page tree: no persistence, no sharing with
  `window.open` windows.
