# Roadmap — Epic 161: ports, channels and clocks of workers

A library that calls a worker as if it were an object (Comlink) did not work: `MessagePort` could not go
to a worker, and the second argument of a worker's `postMessage` was ignored.

## Milestones

| Milestone | What | Where | ✅ |
|---|---|---|---|
| **E161-M1** | A `MessagePort` goes to a worker, comes from one, and joins two of them. `postMessage` of `Worker` and of its scope takes a transfer list: ports, buffers, streams; a wrong one throws. | `js/src/dom/port.rs`, `message.js` | ✅ |
| **E161-M2** | `BroadcastChannel` reaches the frames of its origin and the workers of the page; a frame that is gone and a worker that closes say and hear nothing. | `js/src/dom/port.rs`, `message.js` | ✅ |
| **E161-M3** | A cloned `ImageData` is one. | `js/src/worker/clone.rs` | ✅ |
| **E161-M4** | The timers and `performance.now()` of a worker go by real time. A page and its worker answer each other within a frame. | `js/src/worker/scope.rs`, `dom/timer.rs`, `lib.rs` | ✅ |
| **E161-M5** | The `on…` handler of a port, a worker, an `XMLHttpRequest` … is called where it was set, among the listeners. | `js/src/dom/event.rs` | ✅ |

## How it works

- **Ports.** In one context two ports are records that know each other, as before. When one goes to
  another thread, both get an `End`: the queue it reads and the queue its peer reads, with what waited.
  A message in a queue is plain data, ends of other ports included. A dropped end closes its queue, so
  nothing collects for a port nobody reads; nested ends are dropped without recursion.
- **Waking.** A worker sleeps until a message, the next timer, or a message in one of its ports, which
  rings its bell (`ToWorker::Wake`). The page looks at its ports where it looks at its sockets.
- **Within a frame.** `converse` in `lib.rs`: when something came from outside in a frame, the page waits up
  to 1 ms for the next, 8 ms in all. An idle page waits for nothing.

## Numbers

- WPT, all 340 lists: testharness 3,712 → 3,729 of 4,559, nothing lost; the other kinds as before.
- 300 calls of a worker by Comlink: 4.8 s → 0.2 s (Chrome 0.012 s). An app of ten kinds of calls gives
  what it gives in Chrome.

## Not done

- `SharedWorker`. With ports between threads it needs a table of the running ones and `connect`.
- A `BroadcastChannel` does not reach other pages of the embedder, nor a worker of an opaque origin.
- `OffscreenCanvas`, `WritableStream` and `TransformStream` in a transfer list.
- The `close` event of a port.
- `performance.now()` of a page is still its own clock, not comparable with that of its workers.
- `on…` handlers of the worker's global scope are called after the listeners.
