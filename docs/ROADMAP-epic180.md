# Roadmap — Epic 180: back to where you were

Going back to a page showed its top, or its fragment, and not the place the user had left.

| Milestone | What | Where | ✅ |
|---|---|---|---|
| **E180-M1** | Back, forward and reload scroll to where the entry was left, between documents and between the entries of one. A page that is still shorter than it was has three seconds to grow; if somebody scrolls in the meantime, that counts. `history.scrollRestoration = 'manual'` leaves it to the page. | `crates/engine/src/shell.rs`, `crates/js/src/dom/window.js` | ✅ |
| **E180-M2** | `history.pushState(…, '#x')` no longer scrolls to `#x`; `location.hash = 'x'` still does. | `crates/js/src/dom/navigation.rs` | ✅ |

## Not done

- The scrollers inside a page, the pages in frames, and what was typed into forms.
- `scrollRestoration` reads as what the document set last, also after going back to an entry that has another value, and
  as `auto` in a document that is loaded again.
