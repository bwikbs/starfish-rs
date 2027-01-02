# Epic 233: frames have a history

`html/browsers` of WPT: 557 tests were switched off, most of them about where a window goes and what its scripts are told. A frame had no entries of its own, so `history.back()` in it, or after it went somewhere, did nothing.

## How

| | |
|---|---|
| M1 | The joint session history (`crates/js/src/dom/joint.rs`), held by the top realm: the entries of the window and of its frames, in steps they share. A step is the `id` that `HostRequest::PushState` gives the embedder, so a back button goes through the frames, too. A frame that is made again gets the frames it had. |
| M1 | What replaces an entry: `location` as the document loads (unless the user did something), the first document of a frame, the same URL again. `HostRequest::Navigate` says so. A link makes an entry at any time. |
| M1 | `history.go()` is queued: each call counts from where the one before it leads. Where a script sends a window that is on its way back is ignored. A frame that is sent elsewhere before its `load` has no `load`. |
| M2 | Each entry has its scroll position and `scrollRestoration`. A script that goes to a fragment scrolls there, also in frames, which do not scroll the page around them; the target gets the focus. |
| M3 | `beforeunload`, `pagehide` and `unload` of a document that is left, in its frames too, and `pageshow`. They are trusted and of the right interface; `load` and these are at the document. `BeforeUnloadEvent.returnValue` is a string. The shells tell a page that it is left. |
| M4 | The setters of `location` go where they say, an address that is none throws a `SyntaxError`, and no member of `location` can be changed. `about:blank?x#y` keeps its address. |
| M4 | `window.open()` finds frames by name, `window.stop()` stops what loads in frames, a frame keeps its `window.name`, also when its `name` attribute changes. After a 204 or 205 everything stays as it is. An image, video or sound is a document in standards mode. |

WPT: 31,854 of 33,445 → 31,984 of 33,562. What passes was switched on.

## Not done

- Windows that scripts open: `window.open()` with a new name is still `null`. Most tests of `html/browsers` that are left need one.
- Nobody is asked whether to stay when `beforeunload` says so: the page goes.
- Documents are not kept to go back to (`pageshow` with `persisted`), `pagereveal` and `pageswap` do not come.
- The `Referer` of a navigation and `document.referrer` are of the page around the frame, not of who sent it there.
- `window.stop()` does not stop the parser, and the `load` of an empty `<iframe>` still comes in a task.
- `window.name` of the page itself goes with its document.
- A page without scripts keeps no step for where its frames went.
- `location.ancestorOrigins`; the prototype of `location` can be changed.
- Two tests contradict each other or themselves: `same-document-traversal-cross-document-nav.html` waits for `#1` and then wants `#2`.
