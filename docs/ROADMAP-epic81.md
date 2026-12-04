# Roadmap — Epic 81: script-driven navigation, focus API, form submission

Scripts can react to events but cannot steer the shell: `location.href = …`,
`history.back()`, `element.focus()` do nothing, there are no `focus` / `blur`
events, and a form cannot be submitted. This epic adds a script → shell request
channel and form submission.

Planned for concurrent implementation: M1 is the shared interface (landed
first); M2 (`js`), M3 (`paint`) and M4 (`cli`, tested against a mock `Doc`)
touch disjoint crates and run in parallel; M5 verifies end to end.

| Milestone | Scope | Crates | Done-when | Status |
|-----------|-------|--------|-----------|--------|
| **E81-M1** | **Interface**: `js::HostRequest { Navigate(Url), Reload, HistoryGo(i32), Focus(Option<NodeId>) }`, `ScriptSession::take_requests` / `Page::take_requests` (stubs returning nothing), `Page::form_submission` (stub), and `Page::set_interaction` now also updates the live session document. | `js`, `paint` | compiles; existing tests unchanged | ✅ |
| **E81-M2** | **Script requests**: `location.href` setter / `assign` / `replace` / `reload`, `history.back` / `forward` / `go`, `element.focus()` / `blur()` queue `HostRequest`s; `document.activeElement` and `document.hasFocus()` read the interaction state. | `js` | each API queues the expected request, URLs resolved against the document base (tested) | ✅ |
| **E81-M3** | **Form submission**: `Page::form_submission(node)` builds the GET URL of the form owning a clicked submit button / an Enter-ed text input (successful controls, `application/x-www-form-urlencoded`, `action` resolved against the base). | `paint` | query string matches the checked/typed state (tested) | ✅ |
| **E81-M4** | **Shell**: drains `take_requests` each frame (navigate / reload / history / focus), fires `blur` / `focus` (+ `focusout` / `focusin`) when focus moves, fires a cancelable `submit` and then navigates for a form submission. | `cli` | covered by headless shell tests with a mock `Doc` | ⬜ |
| **E81-M5** | **End to end**: real-`Page` shell tests for script navigation, `focus()`, and submitting a form; example page. | `cli`, docs | covered by shell tests | ⬜ |

## Non-goals (deferred)

- POST submissions, `enctype`, file inputs, `<select>` values, `formaction`.
- `pushState` / `popstate`, `hashchange`, `beforeunload`.
- `window.open`, `target=_blank`.
