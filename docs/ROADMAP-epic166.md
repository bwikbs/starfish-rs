# Roadmap — Epic 166: a window of another origin is one object

About one load of bbc.com in eight took over 110 s (Epic 164 left it open). A profile that names the scripts showed one
of an advertisement that never ends. It looks for a frame in each window above its own:

```js
while (!found) { /* look in w */ if (w == window.top) break; w = w.parent; }
```

`frames.js` made the object for a window of another origin once for each realm. In a frame of a frame of
an advertiser, `parent.parent` was the object of the middle realm, `top` that of the inner one: not equal, for ever.
It takes two nested frames of one origin in a page of another, which not every advertisement has.

| Milestone | What | Where | ✅ |
|---|---|---|---|
| **E166-M1** | The realms of an origin share these objects: `parent.parent === top`, also as a key of a `Map`. | `js/src/frames.rs` (`proxies`, `as_entered`), `js/src/frames.js` | ✅ |

## How it works

- A new realm takes the map of a realm of its origin that is in the page. An opaque origin is of one document, so it
  shares with nobody but those that inherit it. The map goes with the last realm that has it.
- The realm that made an object may be gone, and it is not the one that asks. So `postMessage`, a navigation and the
  `SecurityError` go by the window whose script is running (`entered`). For a navigation this is also what
  decides whether it is allowed.

## Checked with

`e99_frames.rs`, and two pages on two ports, the same as in Chrome: identity, the source of messages, the
realm of errors, and a frame that goes on after the one that made the object was removed. bbc.com: 3 of 23 loads did not
end before; none of 12 now (28 to 52 s, four at a time). Twelve alone would not prove it; the loop above does.

WPT, all 343 lists: nothing lost; `html_iframe` has one test more (62 of 102).

## Not done

- A `contentWindow` a script took before its frame was navigated is still the old window (done in Epic 167).
- `location` of a window of another origin has `href =` and `replace()` only.
