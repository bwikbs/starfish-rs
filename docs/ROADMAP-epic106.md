# Roadmap — Epic 106: storage and optional APIs

Tracking issue #2, epic issue #12. Runs after Epic 108. Goal: the heavy APIs
that C++ starfish builds behind flags and real sites use — IndexedDB, Web
Crypto and `Intl` — behind Cargo features that are off by default, as in C++.

C++ reference (read, not copied): `bwikbs/starfish bfb7295`,
`src/core/modules/indexeddb/`, `src/core/modules/crypto/`, `docs/Spec.md`
build-flag table (`IDB`, `WEBCRYPTO`, `RUNTIME_ICU`, lines 49–62).

## Where it stands

- `indexedDB` is undefined; WPT `indexeddb` 0 / 3.
- `crypto.getRandomValues()` and `crypto.randomUUID()` exist
  (`js/src/globals.rs`, E86-M3); `crypto.subtle` is undefined. WPT
  `webcrypto` 1 / 93 tests, 105 / 4,560 subtests.
- `Intl` is undefined: Boa is built without its `intl` feature.
- Nothing the engine keeps outlives the process: `localStorage` is in memory
  (`js/src/dom/storage.rs`).

## Design

- **Features** of `starfish-js`, passed through `paint`, `engine` and `cli`
  like `workers`: `idb`, `webcrypto`, `intl`. None is in `default`.
- **IndexedDB** (`js/src/idb/`): the API in JS, holding a page's databases
  in memory: object stores and indexes as sorted arrays of keys (IndexedDB
  key order) and structured clones. Transactions run in order; requests and
  events run as tasks. Rust keeps each database in a file under the data
  directory
  (`STARFISH_DATA_DIR`, else `$XDG_DATA_HOME/starfish`, else
  `~/.local/share/starfish`), written when a transaction commits; a page
  opened again finds what it wrote.
- **Web Crypto** (`js/src/crypto/`): `SubtleCrypto` and `CryptoKey` over
  `ring`, which is already in the tree (TLS): `digest` (SHA-1, SHA-256/384/512),
  HMAC, AES-GCM, PBKDF2, HKDF, ECDSA P-256/P-384, Ed25519; `importKey` /
  `exportKey` in `raw` and `jwk`. What `ring` lacks (AES-CBC/CTR/KW, RSA
  signing and encryption, ECDH and X25519 with keys that are not ephemeral)
  rejects with `NotSupportedError`.
- **Intl**: Boa's own `intl` feature (ICU4X). It adds crates to the tree and
  megabytes to the binary; M4 measures both and asks before it lands.

## Milestones

| Milestone | Scope | Files | Done-when | Status |
|-----------|-------|-------|-----------|--------|
| **E106-M1** | This plan; the features `idb`, `webcrypto`, `intl` (empty). | `js/Cargo.toml`, `{paint,engine,cli}/Cargo.toml` | builds with and without each | ✅ |
| **E106-M2** | IndexedDB (feature `idb`), stored in files. | `js/src/idb/` (new) | WPT `indexeddb` recorded; a database outlives a restart | ✅ 189 / 223 tests, 1,511 / 1,563 subtests (`docs/design/E106-M2.md`) |
| **E106-M3** | Web Crypto (feature `webcrypto`); a Boa fix (caught throws leaked the VM stack). | `js/src/crypto/` (new), `third_party/boa_engine` | known-answer tests; WPT `webcrypto` 41 / 93, 24,247 / 27,359 (`docs/design/E106-M3.md`) | ✅ |
| **E106-M4** | `Intl` (feature `intl`): Boa `intl`, size measured. | `js/Cargo.toml`, `js/src/globals.rs` | Korean locale formats; sizes recorded. Measured 2026-12-18: Boa `intl_bundled` needs `temporal` too; the release binary goes from 39.1 MB to 56.9 MB, 33 more crates (ICU4X); no currency format, no `RelativeTimeFormat`. Waits for the user's decision. | ⏸ |
| **E106-M5** | Integration: a CI job with the features on, PARITY. | `.github/workflows/ci.yml` (job `features`: `idb`, `webcrypto`), `docs/PARITY.md` B6, B15, X13 | default build: no regression (tests, golden) | ✅ |

## Non-goals

Shared and service workers' access to IndexedDB, `IDBFactory.databases()`
across processes, quota management, `CryptoKey` in structured clones across
workers, RSA.

Common done-when (every milestone): as Epic 105, and the default build stays
byte-identical in what it renders.
