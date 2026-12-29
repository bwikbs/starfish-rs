# Roadmap — Epic 194: the focus in shadow trees

The Tab key did not go into a shadow tree, so the fields of a web component could not be reached with the keyboard, and
it took no notice of a positive `tabindex`. A click on a component did not give the focus to what is in it.

| Milestone | What | Where | ✅ |
|---|---|---|---|
| **E194-M1** | Tab goes by `tabindex`, then in tree order; a shadow tree, and what a slot shows, has an order of its own at the place of its host or slot. A host that delegates the focus is passed over, and one with a negative `tabindex` with all that is in it. From an element Tab does not go to, it goes on from there. `<template shadowrootdelegatesfocus>` counts. | `crates/paint/src/lib.rs` (`tab_order`), `crates/dom/src/lib.rs` (`delegates_focus`) | ✅ |
| **E194-M2** | A click gives the focus to the nearest element that takes it in the tree that is shown. In a host that delegates, that is its first one, or the one with `autofocus`; if the focus is in there already, it stays. | `crates/paint/src/lib.rs` (`focusable_ancestor`, `focus_delegate`), `crates/js/src/dom/html.js` | ✅ |
| **E194-M3** | `:focus` matches the hosts of what has the focus, and `host.blur()` takes it from the tree of a host that delegates. | `crates/style/src/matching.rs`, `crates/js/src/dom/node.rs` | ✅ |
| **E194-M4** | The test runner gives a driven `timeout=long` test 60 s of page time, as WPT does. All had 10 s. | `tools/wpt/testharnessreport.js` | ✅ |

WPT: 14,722 → 14,763 of 16,544 tests. 5 of the 41 are `timeout=long` tests, which E194-M4 gives more time.

## Not done

- Tab does not go into frames.
- `getSelection()` shows nodes of a shadow tree, and gives no text of one.
- `:focus-within` and `:hover` do not match a slot around what it shows.
