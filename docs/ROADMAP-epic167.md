# Roadmap — Epic 167: the window of a frame outlives its documents

```js
document.body.append(frame);
const w = frame.contentWindow;
frame.src = 'widget.html';
frame.onload = () => w.postMessage('hello', '*');
```

is how pages talk to widgets, and here the message went to the empty document the frame had first. A window was the
global object of one document; it is now, as in HTML, an object of the frame that stands for the global object of
the document it shows.

| Milestone | What | Where | ✅ |
|---|---|---|---|
| **E167-M1** | `contentWindow`, `frames[i]`, `parent`, `event.source` and the `window` of a frame are one object for as long as the frame is in the page. | `third_party/boa_engine` (`object/stand_in.rs`), `js/src/frames.rs` (`create`, `seen`), `js/src/frames.js` | ✅ |

## How it works

- **`StandIn`** is an object of Boa that passes each internal method on. It is the global `this` of the frame's realms; the
  global object, where bare names are looked up, stays what it was. The window of the page itself has none.
- **For the realm it belongs to** it is that realm's global object, also when the frame has gone on. For others it is that of
  the document shown now.
- **Who asks is looked at at each use** (`seen`), not when the window is handed out: when the document is of another
  origin, the use goes to the proxy of `frames.js`. A window that was open may be closed after a navigation, and the reverse.
- In Rust, `FrameState::global` is the realm's (whose timer or listener is it?), `window_of` what scripts get.

## Checked with

The same output as Chrome: a page on two ports that keeps the windows of two frames over three navigations.
`e145_netsec.rs` ("kept" and "left") asks what can be read of a frame whose document leaves in eight ways. Four of its tests had
to say something else for some ways, because the window shows the next document. The same tests with Chrome in place of
this engine: two gave the new answers for all eight ways; one differs for a removed frame (a `TypeError` there, closed
here, as before); one does not end in Chrome, its new answer (`other`) is by reasoning: the next document is of the origin that asks.

Speed: reading `window.v` in a frame 91 → 94 ns, writing 58 → 60 ns; 60 frames as before (5.2 s of processor time).

WPT, all 343 lists: nothing lost, six tests more (`html_postmessage` passes whole, 32 of 32).

## Not done

- A message sent just before the frame is navigated by a script may be lost: the navigation is done before the task.
- The window of the page itself is still its global object (no other page can hold it).
- A node of a document that left cannot be moved to another one (`TypeError`).
