# Roadmap — Epic 86: browsing HTTPS sites

`https://` already loads (rustls; expired, self-signed and wrong-host
certificates are refused), but real HTTPS sites still break: there are no
cookies at all (no `Cookie` header, no `document.cookie`), a failed load in
the window is only printed to stderr (or ends `open`), `example.com` typed
without a scheme is taken for a file, and site scripts stop on missing
globals (`navigator.languages` on example.com, `Element` on wikipedia.org,
`isSecureContext` / `crypto` used by many).

Planned for concurrent implementation: M1 is the shared interface (landed
first); M2 (`net`), M3 (`js`) and M4 (`cli`) touch disjoint crates and run in
parallel; M5 integrates.

| Milestone | Scope | Crates | Done-when | Status |
|-----------|-------|--------|-----------|--------|
| **E86-M1** | **Interface**: `ResourceLoader::cookies(url)` / `set_cookie(url, cookie)` (defaults: none / drop), forwarded by `Rc`, `&T`, `CachingLoader`, `RouterLoader` (http(s) only); `RouterLoader` / `HttpLoader` are `Clone` (a clone shares the agent). | `net` | compiles; existing tests unchanged | ✅ |
| **E86-M2** | **Cookie jar**: `HttpLoader` keeps one jar (shared by its clones, `cookie_store` crate with default features off): every request carries the matching `Cookie` header, every response's `Set-Cookie` is stored — including each redirect hop (follow GET redirects by hand, like POST already does); `Secure` cookies only over https; `cookies()` leaves out HttpOnly; `set_cookie()` cannot create HttpOnly. `base_url_from_input`: an input that is not an existing file and looks like a host (`example.com`, `localhost:8000/x`) becomes `https://…` (`http://` for `localhost` / an IP). | `net` | local test server: a cookie set by one response (and by a 302 hop) is sent with the next request; HttpOnly hidden from `cookies()`; scheme-less inputs (tested) | ✅ |
| **E86-M3** | **Script globals HTTPS sites use**: `document.cookie` get / set through the loader; `window.isSecureContext` (https, file, `http://localhost` / `127.0.0.1`); `crypto.getRandomValues(typedArray)` (QuotaExceededError over 65536 bytes) and `crypto.randomUUID()` from OS randomness (`getrandom`, already in the lock file); `navigator.language` / `languages` / `cookieEnabled`; `Element`, `HTMLElement`, `Document`, `Text` globals naming the node class (`instanceof` and `X.prototype.method` work). | `js` | covered by `js` tests with a cookie-keeping test loader; the two failing statements from example.com / wikipedia.org run | ✅ |
| **E86-M4** | **Shell**: the window keeps one `RouterLoader` for the whole session (cookies survive navigation); a load that fails (DNS, refused, certificate, HTTP error) shows an error page instead — the URL, the reason, a certificate problem called out as such — as a normal history entry (F5 retries, Back returns); the first load of `open` shows it too instead of exiting; `render` still exits 1. | `cli` | error page HTML escaped and naming the reason (tested); `open https://expired.badssl.com/` stays open | ✅ |
| **E86-M5** | **Integration**: real-`Page` shell test (a script sets `document.cookie`, a link navigates, the next page reads it); check against live sites: `https://httpbin.org/cookies/set?a=1` (cookie set on a 302 hop) shows `"a": "1"`; example.com / wikipedia.org render without script errors; example page. | `cli`, docs | covered by shell tests; `render` PNG byte-identical | ✅ |

Found and fixed during M5:

- A `<script>` in the head made the parser grow the body *inside* the head
  (`</script>` popped the script, not the head), so a page starting with a
  script rendered nothing, and with explicit `<head>` / `<body>` tags an
  empty second body sat in the head (`html` crate).
- `Document::insert_before(parent, n, Some(n))` linked `n` to itself and
  looped forever: example.com's `body.prepend(body.firstChild)` hung the
  render (`dom` crate).

## Non-goals (deferred)

- Persisting cookies across runs, the public-suffix list, `SameSite`
  enforcement, third-party cookie blocking.
- Mixed-content blocking / upgrading, HSTS, `Referer` / `document.referrer`.
- A security indicator (no address bar), client certificates, custom CAs.
- Seen on real HTTPS sites, for later epics: CJK text renders as boxes (no
  font fallback to the installed Noto CJK fonts); `margin: auto` with
  `max-width` does not centre; whitespace-only text between two inline
  elements is dropped (`collapse_ws(" ")` returns `""`); per-side borders
  (`border-top`, `border-*-style`, `border-*-color`) are not implemented.
