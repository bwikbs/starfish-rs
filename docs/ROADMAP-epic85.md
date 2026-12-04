# Roadmap — Epic 85: `font` shorthand, History API, POST forms

The `font` shorthand is not implemented at all (`font: 20px serif` is
ignored); scripts cannot change the URL without a load (`pushState`,
`location.hash`, `popstate` / `hashchange`); and forms only submit with GET.

Planned for concurrent implementation: M1 is the shared interface (landed
first); M2 (`style`), M3 (`js`), M4 (`net` + `paint`) and M5 (`cli`, mock
`Doc`) touch disjoint crates and run in parallel; M6 integrates.

| Milestone | Scope | Crates | Done-when | Status |
|-----------|-------|--------|-----------|--------|
| **E85-M1** | **Interface**: `HostRequest::PushState`, `Submission`, `Page::form_request` (GET only) and `Page::traverse` (stub). | `js`, `paint`, `cli` | compiles; existing tests unchanged | ✅ |
| **E85-M2** | **`font` shorthand**: `[style] [variant] [weight] [stretch] size[/line-height] family`, the CSS-wide keywords, system-font keywords as the default font; resets the omitted sub-properties. | `style` | `font: italic bold 12px/2 monospace` sets all five longhands; `font: inherit` works (tested); byte-identical for pages without `font:` | ⬜ |
| **E85-M3** | **History API in scripts**: `history.pushState` / `replaceState` / `state` / `length`, `location.hash` setter queue `HostRequest::PushState`; `ScriptSession::traverse` updates `location` + `history.state` and fires `popstate` / `hashchange`. | `js` | state objects round-trip through `traverse`; `location.href` reflects the pushed URL (tested) | ⬜ |
| **E85-M4** | **POST submission**: `ResourceLoader::post` (HTTP loader sends the body, follows redirects as GET); `Page::form_request` builds `application/x-www-form-urlencoded` bodies for `method=post` (incl. `formmethod` / `formaction` on the submitter). | `net`, `paint` | a POST form's fields arrive in the request body of a local test server (tested) | ⬜ |
| **E85-M5** | **Shell**: `PushState` adds / replaces a history entry without loading; back / forward between same-document entries call `Doc::traverse` instead of loading; submissions carry a POST body to `load`. | `cli` | covered by mock-`Doc` shell tests | ⬜ |
| **E85-M6** | **Integration**: `Page::traverse` → session; the CLI loader posts; real-`Page` shell tests (pushState + back fires `popstate` without a load; POST form); example page. | `paint`, `cli`, docs | covered by shell tests; `render` PNG byte-identical | ⬜ |

## Non-goals (deferred)

- `multipart/form-data`, file inputs, `text/plain` encoding.
- `history.scrollRestoration`, the Navigation API, `beforeunload`.
- `font-stretch` rendering, `font` system-font metrics.
