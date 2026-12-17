# Roadmap — Epic 104: memory budget and light builds

Tracking issue #2, epic issue #10. Runs after Epic 103. Goal: the memory a
page takes is a number the project watches (as the C++ engine does — its
`AGENTS.md`: "heavy or optional web capabilities are compile-time gated and
default off"; `Spec.md` build flag table; `tool/perf_tools/`), caches have
budgets, and the heavy features can be left out of a build.

## Where it stands (measured at M1)

Release build, 2026-12-11, `/usr/bin/time -f %M ./target/release/starfish
bench <page> --frames 3` (peak RSS of load + full renders + viewport,
interaction and mutation frames at width 800):

| Page (local copy) | Peak RSS |
|-------------------|----------|
| Wikipedia "Web browser" (800×8925, 4,064 elements) | 286 MB |
| rust-lang.org (800×7117) | 215 MB |
| Hacker News (800×1224) | 101 MB |
| `docs/examples/demo.html` (800×313) | 45 MB |

`target/release/starfish`: 32.8 MB (not stripped).

Nothing says yet where the bytes are. A full-page RGBA pixmap of the
Wikipedia copy is 28.5 MB and `bench` holds several (the frame, the frame
before, the self-comparison); its DOM is 4,064 elements — a few hundred kB
of names and attributes — so the issue's "DOM compression" (M4) is unlikely
to move the peak by itself. **M2 measures first; M3 and M4 take their
targets from its table** (the 30 % is of the Wikipedia peak, M2–M4 together:
≤ 200 MB).

## Design

- `starfish_dom::MemoryReport { fn bytes(&self) -> Vec<(&'static str, usize)> }`
  (re-exported as `starfish_paint::MemoryReport`): named byte counts of what
  a value owns. Estimates are fine (capacity × element size, plus string /
  vector heaps one level down); each implementation says in a comment what
  it leaves out. Implemented per crate in one new file each
  (`<crate>/src/memory.rs`), reached through one `Page::memory()` that
  concatenates them with a subsystem prefix in the name (`"dom: nodes"`).
- `bench --memory` prints, after the timing rows, peak RSS (`VmHWM` of
  `/proc/self/status`; `n/a` elsewhere) and the table of `Page::memory()`
  after the last frame. Without the flag `bench` prints what it prints now.
- Budgets (M3) are constants next to their cache with a `shortcut:` note on
  when to make them configurable; eviction never changes pixels — an
  evicted entry is decoded / shaped / rastered again.
- Feature gates (M5): `default` keeps today's build exactly; every gate is a
  Cargo feature of the crate that owns the code, forwarded by the crates
  above it up to `starfish-cli`. A gated feature that a page asks for
  degrades as the feature's absence does on the web (no `<script>` run, a
  `<canvas>` shows its fallback box, a web font falls back to the next
  family) — never a panic.

## Milestones

| Milestone | Scope | Files | Done-when | Status |
|-----------|-------|-------|-----------|--------|
| **E104-M1** | **Plan**, the baseline above, `MemoryReport`. | `dom/src/lib.rs` (trait), `paint/src/lib.rs` (re-export), docs | builds; tests pass | ✅ |
| **E104-M2** | **Measure**: `bench --memory` — peak RSS and bytes per subsystem (DOM, author sheets, styles, box tree, display list, hit lists, pixmaps the page keeps, decoded images, glyph / shape caches, fonts, JS heap estimate). A design note with the table for the 3 local copies and `demo.html`, and what the largest three entries are made of (one level down). | `cli/src/bench.rs`, `<crate>/src/memory.rs` (new, one per crate), `Page::memory` in `paint/src/memory.rs` | the named entries of the Wikipedia copy sum to ≥ 60 % of (peak RSS − RSS of an empty page) or the note says where the rest is; `docs/BENCH.md` "Memory" table; timing rows unchanged without the flag | ✅ |
| **E104-M3** | **Caches and fonts** (scope fixed by M2's table): a glyph's outline is made when it is first drawn, not the whole face at once; the vendored fonts are borrowed from the binary; decoded images — a byte budget with LRU eviction; glyph and shape caches — LRU instead of "clear everything at the cap". | `paint/src/font.rs`, `paint/src/image_store.rs`, the rasteriser behind `font.rs` | eviction tests at the budget; renders byte-identical; `fonts: parsed faces` ≤ 5 MB on every page; no bench timing row slower beyond noise | ✅ |
| **E104-M4** | **Frame and session memory** (by M2's table, instead of DOM interning: the DOM is 1.6 MB): raster layers the size of what is drawn into them instead of the page; the session's style / geometry memos dropped once the load has settled; if still short, author sheets shared with the session. | `paint/src/raster.rs`, `js/src/lib.rs` | Wikipedia peak RSS ≤ 200 MB (−30 %, M2–M4 together); renders byte-identical | ✅ |
| **E104-M5** | **Feature gates**: `js`, `canvas`, `svg-filters`, `workers`, `websocket`, `web-fonts` as Cargo features, all in `default`; `--no-default-features` builds, passes its tests and renders `demo.html` (to its own golden if it differs: no script runs). Binary size table (default, minimal, each feature alone off; stripped). | every `Cargo.toml`, `#[cfg(feature)]` boundaries, `.github/workflows/ci.yml` (a minimal-build job) | default build: tests, golden and smoke unchanged; minimal build compiles and tests pass; sizes in `docs/BENCH.md` | ✅ |
| **E104-M6** | **Integration**: memory before / after table, `docs/PARITY.md` feature column, `docs/HANDOFF.md`. | docs | no regression | ✅ |

Order: M2 and M5 in parallel; M3 and M4 after M2 (their scope comes from
its table).

Shared files: `crates/paint/src/lib.rs` and `crates/cli/src/bench.rs` are
edited by M2 and M5 — M2 keeps its code in new `memory.rs` files plus one
call site each; M5 adds `#[cfg]` lines only.

Common done-when (every milestone): `cargo test --workspace` passes with no
warnings; `tests/golden/demo.png` byte-identical; window smoke test exits
124; release `bench` shows no timing row slower than `docs/BENCH.md` "One
mutation" and the Epic 103 table beyond noise; no WPT regression in the
lists you ran.

## Results (M6, 2026-12-17)

| | Before | After |
|---|---:|---:|
| peak RSS, Wikipedia "Web browser" | 280 MB | 188 MB (−33 %; target ≤ 200) |
| peak RSS, rust-lang.org | 210 MB | 96 MB |
| peak RSS, Hacker News | 98 MB | 50 MB |
| peak RSS, `demo.html` / empty page | 43.5 / 40.5 MB | 17.2 / 13.0 MB |
| program, stripped: default / minimal | 27.6 MB / – | 27.6 / 15.0 MB |

Per subsystem and the build sizes: `docs/BENCH.md` "Memory", "Build sizes".

- **What it cost:** rendering the whole Wikipedia page once went from 40 to
  47 ms (page faults of freshly mapped layers, `docs/design/E104-M4.md`); the
  other timing rows are equal or better.
- **M4 is not what the issue said.** M2 measured the DOM at 1.6 MB, so interning
  names could not give 30 %; the layers and the script side's memos did.
- **WPT:** every list (14,936 tests) with the epic's first and last program:
  six differences, all in network tests; rerun three times each, both programs
  give the same varying results. No regression. The run is the new
  `tests/wpt/baseline/`, the first complete one since Epic 98
  (`docs/WPT.md`).
- **Found on the way:** CI had been red since Epic 98 — the Clippy step failed
  and the golden check after it never ran. Fixed.
- **Not done:** the JavaScript heap (about 52 MB on Wikipedia) is Boa's and
  stays the largest part after the frames `bench` holds.
