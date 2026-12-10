# Roadmap — Epic 97: measurement base — WPT runner, CI, parity table

Tracking issue #2 (plan "starfish-rs 확장 계획 (Epic 97–106)"), epic issue #3.

Why: after Epic 96, starfish-rs has broad HTML / CSS / layout / paint
coverage but no way to say *how compatible* it is. There is no WPT runner, no
CI, and no record of which parts of the C++ starfish surface exist here. This
epic makes every later epic prove its gains as a WPT pass-rate change, and
its baseline re-orders Epics 98–102.

## C++ reference (bwikbs/starfish `bfb7295`, read only — no code is copied)

- `docs/wpt.md` — scope (testharness / reftest / crashtest), completion
  protocol, reftest limits (no fuzzy, non-exact imgdiff), crashtest markers.
- `tool/wpt/inject_report.js` — the `WPTR PASS|FAIL|DETAIL|DONE|CRASHOK`
  console contract served as `/resources/testharnessreport.js`.
- `tool/wpt/scripts/wpt_runner.py`, `wpt_reftest.py`, `wpt_server.py`.
- `tool/wpt/{testharness,reftest,crashtest}_lists/*.res` — 133 / 91 / 91
  lists of WPT URLs (`#`-prefixed lines are skipped, with an
  `[auto-fail…]` / `[vacuous-pass…]` reason).
- Pinned WPT = C++ `third_party/wpt` submodule commit
  `1c48107720ef32bd1192d19d92ed5f80c9b625d0`.

## Interfaces (landed in M1)

`crates/cli/src/wpt/mod.rs`:

- `WptKind { Testharness, Reftest, Crashtest }`,
  `WptOutcome { Pass, Fail, Timeout, Crash, Error }`.
- `TestResult { url, kind, outcome, subtests: Vec<Subtest>, ms }`,
  `Subtest { name, pass, message }`; `write_results(path, &[TestResult])` /
  `read_results(path)` — the JSON schema of `tests/wpt/results/<list>.json`:
  `[{"url":…, "kind":"testharness", "outcome":"pass", "ms":12,
  "subtests":[{"name":…, "pass":true, "message":null}]}]`.
- `parse_list(text) -> Vec<String>` (`.res` → URLs, `#` lines skipped);
  `WptKind::of_list(path)` from the list's directory (`testharness/` or the
  C++ `testharness_lists/`).
- `run_child(args, timeout) -> ChildRun { stdout, stderr, status, timed_out,
  ms }`: runs this `starfish` binary (status `None` = signal or timeout).
- `RunOptions { timeout }`; `starfish wpt run <list> [--kind] [--out]
  [--jobs N] [--timeout S] [--wpt-dir DIR] [--no-serve]` runs the list on N
  threads through `harness::run_one` / `reftest::run_one` /
  `crashtest::run_one` (stubs returning `Error` until M2–M4) and writes
  `tests/wpt/results/<kind>/<list>.json`; `starfish wpt report` →
  `report::run` (stub until M4).
- `serve::WptServer::start(wpt_dir, aliases)` — `python3 wpt serve` in the
  checkout (its own process group, killed on drop), healthy when port 8000
  answers; `aliases` `(url_path, contents)` replace checkout files through
  `--alias_file` — M2 supplies `harness::aliases()` (our
  `/resources/testharnessreport.js`).
- `starfish render --wpt` (hidden): `RouterLoader::for_wpt` — WPT's test
  hosts (`web-platform.test`, `not-web-platform.test`, subdomains) resolve to
  127.0.0.1 in `net` (`is_wpt_host`, a ureq resolver), so no `/etc/hosts`
  entries are needed.

Each test is a child `starfish render --wpt` process (crash and timeout
isolation), judged from its output (`[console]` lines, the PNG).

## Milestones

Each milestone owns its files. New tests go in `#[cfg(test)] mod e97_tests`
at the end of a file you own. Design note per milestone:
`docs/design/E97-Mk.md` with a "C++ reference" section (C++ files read,
`Spec.md` sections, WPT lists used).

| Milestone | Scope | Files | Done-when | Status |
|-----------|-------|-------|-----------|--------|
| **E97-M1** | **Plan** + shared types, JSON schema, list reader, `starfish wpt` skeleton, `WptServer`, test-host routing. | `cli/src/wpt/mod.rs`, `cli/src/wpt/serve.rs`, `cli/src/main.rs` (subcommand, `--wpt`), `net/src/{http,router}.rs` (test hosts), docs | builds; `starfish wpt --help`; list / JSON / child runner tested; host routing tested | ✅ |
| **E97-M2** | **testharness runner**: `tools/wpt/fetch.sh` (pinned WPT into `target/wpt`, or `WPT_DIR`), our own `/resources/testharnessreport.js` bridge (written fresh after the `WPTR` contract), per-test timeout, `--jobs N`. | `cli/src/wpt/harness.rs`, `tools/wpt/` (`serve.rs` fixes if `wpt serve` needs them) | `dom_basic.res` gives a result JSON; deliberately failing / hanging local tests give Fail / Timeout (tested) | ✅ |
| **E97-M3** | **reftest runner**: test and `rel=match/mismatch` refs rendered at 800×600 and compared byte-exact outside `<meta name=fuzzy>` (`maxDifference`, `totalPixels`); wait for `reftest-wait` to clear. | `cli/src/wpt/reftest.rs` | same / different / fuzzy-allowed unit tests; `css_css-flexbox` result JSON | ✅ |
| **E97-M4** | **crashtest runner + lists + report**: copy C++ `.res` lists into `tests/wpt/lists/{testharness,reftest,crashtest}/` (first line: source commit); `starfish wpt report` prints per-area / per-kind pass/total (markdown) and compares with previous results (regression → exit 1). | `cli/src/wpt/crashtest.rs`, `cli/src/wpt/report.rs`, `tests/wpt/lists/` | report output and regression exit code (tested) | ✅ |
| **E97-M5** | **CI and repo cleanup**: `.github/workflows/ci.yml` (build, `cargo test --workspace`, clippy, golden PNG), `wpt-nightly.yml` (scheduled, results as artifact); remove the committed binaries `final_test` / `test_tan` and add `.gitignore`; current golden at `tests/golden/demo.png`. | `.github/`, `.gitignore`, `tests/golden/`, root binaries | CI green on `main`; a golden mismatch fails CI (checked once) | ✅ |
| **E97-M6** | **`docs/PARITY.md`**: one row per C++ `docs/Spec.md` section (HTML tags, DOM interfaces, CSS properties, @-rules, media features, HTTP/CORS/CSP, SVG, extra APIs): C++ support / rs state (none / partial / done) / owning epic / WPT list / pass rate. rs state from code search + small probe pages. | `docs/PARITY.md`, `tools/parity/` | every top-level `Spec.md` section present; each "none" has a one-line reason (probe result) | ✅ |
| **E97-M7** | **Integration**: run every list for the baseline → `docs/WPT.md`; HANDOFF gets the WPT how-to; confirm the Epic 98–102 order (lowest pass rate × highest real-site impact first). | docs | baseline table committed; order decision recorded | ✅ |

## Results (M7)

Baseline in `docs/WPT.md` (all 315 lists, 14,266 tests): testharness 543 /
3,879 (14.0 %; subtests 3,675 / 14,080), reftest 4,095 / 8,951 (45.7 %),
crashtest 1,416 / 1,436 (98.6 %). Committed as `tests/wpt/baseline/`
(compact: no failure messages) for `starfish wpt report --baseline`.
`docs/PARITY.md` has the pass rates and no `unassigned` rows left.

**Order decision:** a new **Epic 107 — core web-compat gaps** runs next (the
13 engine panics, XML / XHTML parsing, DOM interface objects and events,
CSSOM / colour serialisation, CSS units, `@import`, missing properties,
media features), then Epics 98 → 102 → 100 → 99 → 101; 103–106 after them.
Reasons in `docs/WPT.md` "Order of the next epics".

### Found and fixed during integration

- `python3 wpt serve` sets up a pip-enabled virtualenv first and fails where
  pip is missing: `WptServer` runs the checkout's `tools.serve` directly.
- Another session's `wpt serve` held port 8000 for hours: `--port-offset N`
  moves every fixed port through `--config` and rewrites the test URLs.
- Back-to-back lists failed with "port in use" (the per-port servers exit
  after the parent): dropping `WptServer` waits until its port is free.
- `ChildRun::stderr` was never read: stderr goes to `/dev/null`, and the
  `#[allow(dead_code)]` on `mod wpt` is gone.
- First GitHub CI run on `main` green (build, test, clippy, golden); the
  "golden mismatch fails CI" check was done locally (M5), not with a PR.

Common done-when (every milestone): `cargo test --workspace` passes with no
warnings; `demo.html` golden PNG byte-identical; window smoke test exits 124;
no release `bench` regression.

Shared-machine note: another session may already hold port 8000 with its
own `wpt serve`; `run` refuses to start a second one (`--no-serve` reuses
the running server only if it serves our bridge).

## Test pages

WPT checkout: `tools/wpt/fetch.sh` or `WPT_DIR=<existing checkout at the
pinned commit>`. `wpt serve` needs Python 3.

## Non-goals (deferred)

- wdspec, print-reftest, manual and visual tests; testdriver beyond what
  E105-M4 adds.
- HTTPS (8443) and HTTP/2 (9000) test URLs (need trust for the WPT
  certificate): counted as Error / skipped in the baseline.
- Workers in tests (no workers until Epic 102).
