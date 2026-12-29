# Roadmap — Epic 187: two slow things

A WPT reftest took 11 of its 20 seconds and timed out on a busy machine; each page with a worker took 4 seconds.

| Milestone | What | Where | ✅ |
|---|---|---|---|
| **E187-M1** | A border whose sides have different colours looked up the side of each pixel up to 17 times. The part of a side is convex, so the rows are filled by runs. The same pixels; that reftest's page takes 0.5 s instead of 10.1 s. | `crates/paint/src/border.rs` | ✅ |
| **E187-M2** | `render` waited until a worker had said nothing for 4 s, and gave up on its messages after that. It knows when all workers of a page have nothing to do, and goes on then: 0.65 s instead of 4.2 s for a page with one. | `crates/js/src/dom/port.rs`, `tasks.rs`, `worker/` | ✅ |

## Not done

- A worker that has a worker of its own never rests, so a page with nested workers waits as before. So does one whose worker
  has a timer that repeats, or an open socket.
- Sockets and `EventSource` of the page: nobody knows whether more comes, so they keep the 4 seconds.
