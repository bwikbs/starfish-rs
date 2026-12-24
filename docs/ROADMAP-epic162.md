# Roadmap — Epic 162: the network does not hold up the engine

Of 36 public pages, five took over 90 s. In three of them 75 to 88 % of the time went by waiting for
one request after another: scripts, images, frames, `fetch()` and `XMLHttpRequest` each stopped the thread
of the engine until the answer was there, and a dead server stopped it for 30 s each time.

## Milestones

| Milestone | What | Where | ✅ |
|---|---|---|---|
| **E162-M1** | Loads on threads: 6 for a host, 32 in all. Who wants an answer that is on its way waits for that one. | `net/src/flight.rs`, `router.rs`, `fetch.rs` | ✅ |
| **E162-M2** | Scripts run when they are there; `async = false` keeps the order. `script.async` is true for a script a script makes. Images, `fetch()` and `XMLHttpRequest` do not block; `timeout` and `abort()` work while a request is on its way. | `js/src/dom/script.rs`, `resource.rs`, `fetch.rs`, `xhr.js` | ✅ |
| **E162-M3** | Frames load beside each other. `load` waits for what it has to, 10 s without news and 30 s in all at most, not counting what the page itself does. `document.open()` drops the listeners of the old document. Channels hear a worker in the order it spoke. | `js/src/frames.rs`, `lib.rs`, `dom/write.rs`, `dom/port.rs` | ✅ |
| **E162-M4** | The kerning between two texts is measured once for each set of features and axes, not at each layout. | `paint/src/font.rs` | ✅ |

## How it works

- **Flights.** `fetch::start` sends a load on a thread and gives a `Ticket`, which tells when it is over.
  `fetch::load` for the same address takes the answer, waiting if it must, so what still loads
  synchronously shares it. An answer that the policy of who asked did not allow is given to nobody.
- **The page looks.** Nothing runs in the page from another thread: `settle` looks at the tickets where it
  looks at sockets and workers.
- **Loaders without threads** (those of the tests, `data:`, `file:`) load at once, as before.

## Numbers

- 34 public pages, one load each before and with the last build, on the same machine: 27 are faster, the median
  went from 28 s to 18 s. Over 90 s before: bbc.com 36 s, arstechnica.com 24 s, daum.net 31 s, cnn.com 86 s now.
  naver.com 36 → 9 s, tailwindcss.com 44 → 21 s, stripe.com 78 → 50 s. One load says little: the same build
  gave 10 to 21 s for tailwindcss.com and 26 to 50 s for stripe.com.
- Slower in that run: angular.dev, svelte.dev, ikea.com and web.dev by 2 to 4 s, figma.com, slack.com. Loaded again,
  figma.com took 53 s three times (80 s before), svelte.dev 11 and 16 s (17 s before).
- samsung.com still takes over 100 s: a script of the page computes for over a minute. So does one of the pages
  that slack.com gives by turns, before and after.
- WPT, all 340 lists: testharness 3,729 → 3,738 of 4,559, nothing lost; the other kinds as before.

## Not done

- The imports of a module, the answer to a form in a frame and a style sheet that a script puts in are still
  waited for.
- An abort does not stop the request itself; nobody waits for it.
- `loading=lazy` loads like any other image.
- A window shows nothing before `load`.
- cnn.com takes over 70 s: now it is styles, computed again for each change, not the network.
