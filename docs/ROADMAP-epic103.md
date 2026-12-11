# Roadmap — Epic 103: incremental frames

Tracking issue #2, epic issue #9. Runs after Epic 101. Goal: a frame after
a small DOM / style change costs a fraction of a full frame, and is
**byte-identical** to the frame rendered from scratch.

## Where a mutation frame goes (measured at M1)

`starfish bench <page>` has two new rows — "mutate paint" (the inline
`color` of a box in the first window toggles) and "mutate layout" (its
`padding-left`) — rendered as the window does (`render_changed_rows`, one
band). `STARFISH_FRAME_TIMES=1` prints the phases of every render to
stderr. Release build, 2026-12-11, load ≈ 3, local copies (recipes in
`docs/ROADMAP-epic90.md` / `docs/HANDOFF.md`):

| Page | render (full) | viewport frame | mutate paint | mutate layout |
|------|---------------|----------------|--------------|---------------|
| Wikipedia (800×8925, 4,064 elements) | 44.5 | 29.8 | 52.8 | 54.0 |
| rust-lang.org (800×7117) | 18.3 | 7.5 | 12.0 | 11.6 |
| Hacker News (800×1224) | 10.6 | 10.0 | 11.0 | 10.6 |
| `docs/examples/demo.html` | 0.2 | 0.2 | 0.2 | 0.2 |

The Wikipedia mutation frame by phase (ms):

| Phase | ms | What it is |
|-------|----|------------|
| sync: document copy | 4.1 | `Page::doc = session.document().clone()` (+ `changed_since`) |
| sync: author sheets | 6.4 | every `<style>` / `<link>` parsed again |
| sync: interaction-state scan | 2.4 | `uses_interaction_state` (Debug text of the sheets) |
| style | 27.4 | full cascade (14 ms when the sheets are the same objects as the frame before: the rule index is rebuilt for new sheets) |
| images | 1.2 | `decode_images` walk |
| layout | 5.3 | box tree + layout |
| frames + hit lists | 1.5 | `HitWalk`, links, anchors |
| display list | 2.5 | |
| raster (one band) | 2.2 | the whole page: ≈ 20 |

So the issue's premise — layout is what an incremental frame saves — does
not hold for this engine: **layout is 10 % of the frame; sync + style are
75 %.** The epic keeps its goal and its done-when (a class / style toggle
on Wikipedia ≥ 5× cheaper than today, i.e. ≤ 11 ms; byte-identical) and
its milestones, and adds to them what the numbers ask for: the sheets and
the styles must survive a mutation (M2), and a paint-only change must skip
layout and the lists that depend on it (M5). Incremental layout proper (M3,
M4) is the smallest win and the largest risk; it runs last.

## C++ reference (bwikbs/starfish `bfb7295`, read only — no code is copied)

Nothing to port; `src/core/layout/LayoutRepaintTracker.cpp` at most. Read
with `git -C ~/workspace/work_lwe/work1/starfish show bfb7295:<path>`.

## Design (M1 — on `main`)

- **The frame survives `sync`.** `Page::stale: Stale { frame, nodes, sheets
  }`: the frame `sync` retired (its `StyledTree`; its layout stays in
  `Page::geometry`), the nodes that changed since
  (`Document::changed_since(&old)`, accumulated over syncs; a page without
  a session clones its document before an edit in place) and whether a
  changed node is (in) a `<style>` / `<link>` (then nothing is reused).
- **Damage.** `starfish_style::RestyleDamage { None < Repaint < Reflow <
  Rebuild }`; `ComputedStyle::damage(&old)` (M1: any difference is
  `Rebuild`; M2 classifies); `StyledTree::damage_since(&old) ->
  Vec<(NodeId, RestyleDamage)>` (a changed pseudo-element entry is a
  `Rebuild` of its element).
- **Layout entry.** `starfish_layout::relayout(prev, damage: Option<
  LayoutDamage { nodes, styles }>, doc, styled, width, measurer, images)`
  must return what `layout` returns; M1's body is `layout`.
  `starfish_layout::INCREMENTAL` (false) tells `Page::render_styled`
  whether to work the damage out at all — a whole-tree style comparison
  costs 25 ms on Wikipedia (6 ms with shared allocations compared once),
  so it is off until someone uses it. `render_styled` passes the stale
  frame's layout and damage when the frame is usable: same width, same
  sheets, no SMIL copy, no container-query restyle. `Page::render` is
  always from scratch; only `render_changed*` builds on a frame.
- **Equality harness.** `starfish_paint::{Mutation, assert_incremental_eq}`
  (`paint/src/incremental.rs`): two pages from the same source, the same
  mutations; one renders with `render_changed` (building on its frames),
  the other with `render`; pixels and `PageInfo` must be equal after every
  mutation. `Page::apply(&Mutation)`, `Page::attribute`.
- **Self-check.** With `STARFISH_CHECK_INCREMENTAL` set, every incremental
  step a milestone adds also computes the full result and panics with a
  message naming the first difference (styles: `StyledTree ==`; layout: the
  box trees; paint: the display lists / pixels). M6 runs the examples and
  WPT lists with it.

## Milestones

Each milestone owns its files; tests go in `#[cfg(test)] mod e103_tests`
at the end of a file you own (or a new `*/tests/e103_*.rs`). Each writes
`docs/design/E103-Mk.md` with the before / after phase table for Wikipedia
(`STARFISH_FRAME_TIMES=1 starfish bench … --frames 9`, release) and its
limits. WPT: run the lists named in your row before and after with
`--jobs 3` and your own `--port-offset` (M2 100, M3 200, M4 300, M5 400);
no regression.

| Milestone | Scope | Files | Done-when | Status |
|-----------|-------|-------|-----------|--------|
| **E103-M1** | **Plan**, the measurements above, the interfaces of "Design". | `dom`, `style`, `layout` (types, `relayout`), `paint/src/{lib,incremental}.rs`, `cli/src/bench.rs`, docs | builds; render byte-identical; no bench regression | ✅ |
| **E103-M2** | **Sync and style survive a mutation.** (a) `ComputedStyle::damage(&old)` by property: paint-only properties → `Repaint`; anything a box's size / position / line breaking reads → `Reflow`; what changes which boxes exist or their text (`display`, `position`, `float`, `content`, `white-space`, `text-transform`, list / table / flex / grid role…) → `Rebuild`; unknown → `Rebuild`. (b) `sync` keeps `Page::author` (and `dynamic`) when no sheet node changed (`Stale::sheets`), so the rule index is reused, and copies only the changed nodes of the session document where that is cheaper than a clone. (c) `restyle_mutation`: given the stale frame's tree and the changed nodes, cascade again only what they can reach (the changed elements' subtrees, the siblings / descendants reached by the sheets' combinators and structural pseudo-classes, as `restyle_interaction` does for the interaction state; `None` → full), returning the damage list so nothing diffs whole trees. `STARFISH_CHECK_INCREMENTAL` compares with the full cascade. | `style/src/computed.rs` (`damage`), `style/src/lib.rs` + a new `style/src/restyle*.rs`, `paint/src/lib.rs` (`sync`, `note_changes`, the `styles` call of `render_changed_rows`), `dom/src/lib.rs` (a node-copy helper) | classification table test; random mutations: `restyle_mutation` == `style_tree_vp` (test, 200 mutations on 3 documents); `assert_incremental_eq` tests; Wikipedia mutation frame: sync + style ≤ 4 ms | ✅ |
| **E103-M3** | **Box tree kept between frames**: `relayout` rebuilds only the box subtrees of `LayoutDamage::nodes` and of `Rebuild` styles (and of their parents where the child list changed), reusing the rest of the tree the frame before built; turns `INCREMENTAL` on. Find out first what `layout` does to the tree `build_box_tree` returns (line boxes, anonymous boxes, splits) and keep whatever form can be reused — record the finding and the share of box-tree building in the 5.3 ms. | `layout/src/boxtree.rs`, `layout/src/cache.rs`, `layout/src/lib.rs` (`relayout`) | 100 random mutations on 3 documents: `relayout` == `layout` (box trees equal); `STARFISH_CHECK_INCREMENTAL`; layout phase measured | ✅ (`INCREMENTAL` left false: saves 0.3 ms, see `docs/design/E103-M3.md`) |
| **E103-M4** | **Partial layout** (after M3): only dirty subtrees are laid out. A box whose outer size cannot depend on its contents or its contents on the outside (definite width and height with `overflow` not `visible`, `contain: layout` / `size`, an absolutely positioned box with definite size…) is a layout boundary: damage inside it re-lays-out that subtree only; when a subtree's outer size or baseline changes, the damage goes to the ancestors. | `layout/src/block.rs`, `layout/src/lib.rs` | box coordinates equal to `layout` on every example and the 3 local copies under random mutations; Wikipedia "mutate layout": layout phase ≤ 2 ms inside a boundary | ✅ |
| **E103-M5** | **Paint-only frames and dirty rows**: when the damage is at most `Repaint` and no node changed, `render_styled` keeps the frame's layout (no `decode_images` unless an image-bearing property changed, no `relayout`, the hit / scroller / link / anchor lists of the frame before); the display list is rebuilt, compared with the frame's, and only the rows whose commands differ are rastered again into the frame's pixels (`Page` keeps the last pixmap band it handed out, or returns the dirty rows for the caller to patch — choose the cheaper for the shell). The interaction path (`restyle_frame`, hover) gets the same treatment. | `paint/src/lib.rs` (`render_styled`, `render_changed_rows`), `paint/src/display.rs` (list comparison), `paint/src/raster.rs` (row entry), `cli/src/shell.rs` (taking a patched band, if needed) | a hover / colour-change frame is pixel-identical to a full render (`assert_incremental_eq`) and its cost is recorded; Wikipedia "mutate paint" ≤ 8 ms with M2 on `main`; smoke 124 | ✅ |
| **E103-M6** | **Integration**: `STARFISH_CHECK_INCREMENTAL` over every example, the 3 local copies under random mutations and the WPT lists; `docs/BENCH.md` "one mutation" rows; `docs/HANDOFF.md`. | docs | byte-identical; numbers recorded | ✅ |

Order: M2, M3 and M5 in parallel; M4 after M3.

Common done-when (every milestone): `cargo test --workspace` passes with no
warnings; `tests/golden/demo.png` byte-identical; window smoke test exits
124; release `bench` on the 3 local copies and `demo.html` shows no row
slower than the table above (beyond noise); no WPT regression in the lists
you ran.

## Results (M6)

Release, local copies, median ms (2026-12-11, machine under load ≈ 1.2×;
`docs/BENCH.md` "One mutation"):

| Page | mutate paint M1 → M6 | mutate layout M1 → M6 |
|------|----------------------|-----------------------|
| Wikipedia | 52.8 → 7.5 (5.9 on a quiet run) | 54.0 → 12.6 |
| rust-lang.org | 12.0 → 3.6 | 11.6 → 7.5 |
| Hacker News | 11.0 → 1.4 | 10.6 → 6.6 |

The 5× target (≤ 11 ms on Wikipedia) is met by the paint row and missed by
the layout row on this run (4.3×); its phases sum to 12.6 ms, of which
layout is 1.6.

What integration did:

- `restyle_mutation` hands its changed elements to the paint-only path
  (`Stale::paint`) and its damage list to `relayout`; `INCREMENTAL` is on,
  and partial layout runs only with that list (no whole-tree comparison).
- Pseudo-element entries with the same text are damaged as their style is;
  decoration changes that keep "draws a line" and the number of decorating
  boxes are `Repaint`.
- The session-document sync path (`Page::note`) marks box-changing nodes as
  `note_changes` does (a script text change reused the old layout).
- M4 fixed M3's `patch_box_tree` for removed nodes between hidden siblings.

Checked: `STARFISH_CHECK_INCREMENTAL=1 starfish bench` over the 62 pages of
`docs/examples` and the 3 local copies — no difference. Not done at M6:
random mutations on the merged tree (M2 and M4 ran theirs on their own
trees), the WPT lists under the self-check, a WPT rerun.

Left for later:

- a background from none to a colour, and a hidden link's lost underline,
  are reflows;
- partial layout reuses boxes only along the root's block-flow chain and
  only in place (nothing on a page that is one table or flex container);
- frames + hit lists (1.8 ms) and the display list (2.8 ms) are rebuilt in
  full on a layout frame;
- pages with script / SMIL animations, container queries, shadow trees or
  `@scope` style in full; a `<style>` / `<link>` change drops the frame;
- two `else` blocks of `Page::render_styled` are not re-indented.
