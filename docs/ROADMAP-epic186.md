# Roadmap — Epic 186: cookies and headers over the DevTools Protocol

A client could not keep a login: neither read the cookies of a context nor set them.

| Milestone | What | Where | ✅ |
|---|---|---|---|
| **E186-M1** | `Network.getCookies`, `getAllCookies`, `setCookie(s)`, `deleteCookies`, `clearBrowserCookies`; `Storage.getCookies`, `setCookies`, `clearCookies` for a browser context. HttpOnly ones too. | `crates/net/src/jar.rs`, `crates/cdp/src/cookies.rs` | ✅ |
| **E186-M2** | `Network.setExtraHTTPHeaders` and `setUserAgentOverride` (`Emulation`, too), with `navigator.userAgent`, `platform` and `languages`; until the session ends. | `crates/cdp/src/traffic.rs`, `crates/js/src/inspect.rs` | ✅ |
| **E186-M3** | `Network.requestWillBeSent` names the `User-Agent` that is really sent. | `crates/cdp/src/traffic.rs` | ✅ |

Checked with `puppeteer-core` and `playwright-core` (not in the repository): cookies of a context, `storageState` saved
and restored, headers, the user agent.

## Not done

- `navigator` changes with the next document. Frames made by a script later, and workers, keep the usual one.
- `userAgentMetadata` (client hints), partitioned cookies, priorities.
- `Network.getCookies` without URLs gives those of the page, not of its frames.
- `Storage` other than cookies.
