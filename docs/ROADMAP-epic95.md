# Roadmap — Epic 95: incremental restyle on interaction, shadows, dynamic scripts

What Epic 94's integration and its milestone profiles showed:

- **A Wikipedia hover takes 41 ms, and none of it is painting**: about half
  is `Page::render_changed` comparing the whole new `StyledTree` with the kept
  frame's (`ComputedStyle::eq`, hashing inside it), the rest a full restyle of
  the document — for a state change that touches a handful of elements.
- **`box-shadow: inset` is drawn as an outer shadow** (the parser ignores
  `inset`), and only the first of several comma-separated shadows is kept.
- **Layout leftovers**: a nested flex container does not use its flexed /
  stretched size as its own definite height; an absolutely positioned box with
  no positioned ancestor resolves percentages against the document, not the
  initial containing block (the viewport); grid stretches replaced items
  (`normal` is treated as `stretch`) and ignores `max-*` when stretching.
- **Decoration leftovers**: wavy / dotted / dashed lines restart their
  pattern at each word; a text under two decorating boxes draws both lines
  with one box's values; `<u>a </u>b` leaves the space inside `u` blank.
- **Scripts that insert scripts**: a `<script src>` (or inline `<script>`)
  added by a script is never run — common on real sites (loaders, analytics,
  widget embeds).

Planned for concurrent implementation; each milestone owns its files. Put new
tests in a `#[cfg(test)] mod e95_tests` at the end of a file you own (not
`layout/src/lib.rs`).

| Milestone | Scope | Files | Done-when | Status |
|-----------|-------|-------|-----------|--------|
| **E95-M1** | **Plan** (this file). | docs | — | ✅ |
| **E95-M2** | **Incremental restyle on interaction state** (byte-identical): when only hover / focus / active / caret state changed since the kept frame, restyle only the elements whose style can change (the elements entering / leaving the state, plus what rules with the state pseudo-class in a non-subject compound can reach — descendants / siblings; fall back to a full restyle when unsure), reuse every other node's style, and decide "unchanged" without comparing the whole tree. Profile first. | `style` (lib.rs, cascade.rs, matching.rs, rule_index.rs), `paint` (lib.rs `Page` styles / `render_changed`) | every test unchanged; all renders and every `bench` interact frame byte-identical to a full restyle (assert it in a test over a page with `:hover` descendant / sibling rules); Wikipedia `interact` ≥ 50 % lower; HN / rust-lang.org not slower | ⬜ |
| **E95-M3** | **Inset and multiple shadows**: `box-shadow` keeps every comma-separated shadow (painted back-to-front, first on top) and `inset` (drawn inside the padding box, clipped to it, offset / blur / spread inverted per CSS Backgrounds §7.1); `text-shadow` lists too if cheap. | `style` (properties.rs shadow parsing, computed.rs shadow type), `paint` (display.rs `emit_shadow`, raster.rs shadow paths) | `inset 0 0 0 10px red` paints a 10 px inner ring (tested); two shadows both paint in order (tested); single outer shadows byte-identical; `demo.html` PNG byte-identical; examples / local copies compared | ⬜ |
| **E95-M4** | **Layout leftovers**: a flex container that is itself a flexed / stretched flex item uses that size as its definite height for its own items; an absolutely positioned box whose containing block is the initial containing block resolves percentage `height` / `top` / `bottom` against the viewport; grid `justify/align-self: normal` does not stretch replaced items (Grid §6.2), and stretching respects `max-width` / `max-height`. | `layout` (flex.rs, grid.rs, block.rs, lib.rs positioned boxes) | nested `display:flex;flex-direction:column;height:300px` > `flex:1;display:flex;flex-direction:column` > `flex:1` > `height:100%` resolves (tested); `position:absolute;height:50%` with no positioned ancestor = half the viewport (tested); a grid `<img>` keeps its aspect ratio (tested); `demo.html` PNG byte-identical; examples / local copies compared | ✅ |
| **E95-M5** | **Decoration leftovers**: wavy / dotted / dashed decorations keep their pattern phase across the words of a decorating box on a line; a text under several decorating boxes draws each box's lines with that box's values; a decorating box's trailing space before text outside it is covered (`<u>a </u>b`). | `paint` (display.rs `emit_text` / decoration helpers), `layout` (inline.rs `deco_trail` code), `style` (computed.rs decoration fields only) | wavy underline over three words is one continuous wave (tested by comparing with one run of the same text); `<p underline red><span overline blue>x` → red underline, blue overline (tested); `<u>a </u>b` underlines the space (tested); `demo.html` PNG byte-identical; examples / local copies compared | ⬜ |
| **E95-M6** | **Scripts inserted by scripts**: a `<script>` element inserted into the document by a script (`appendChild`, `insertBefore`, `innerHTML` does **not** run per spec, `document.createElement('script')` + `src`) runs — inline at insertion, external after its fetch (async semantics: in insertion order relative to other dynamic scripts unless `async`), then fires `load` / `error`; `document.currentScript` set while it runs. | `js`, `net` (if fetching needs it), `html` (only if needed) | `var s=document.createElement('script'); s.src='a.js'; s.onload=…; document.head.appendChild(s)` runs `a.js` then `onload` (tested); an inserted inline script runs at insertion (tested); `innerHTML='<script>…'` does not run (tested); a 404 fires `error` (tested); `demo.html` PNG byte-identical; HN / rust-lang.org / Wikipedia copies compared | ⬜ |
| **E95-M7** | **Integration**: local copies before / after (re-bench **all** local copies, interleaved with the pre-epic binary); `docs/examples/e95.html`; `docs/BENCH.md`; `docs/HANDOFF.md`. | docs | covered by the milestone tests | ⬜ |

## Test pages (not committed — external content)

Recipes for local copies are in `docs/HANDOFF.md` §4.3 and
`docs/ROADMAP-epic90.md` "Test pages". Profiling: `docs/HANDOFF.md` §3. The
Wikipedia copy fetches some images from the network (an icon fetch can fail):
compare its renders over several runs, and give the gdb profiler ≥ 25 s of
warm-up.

## Non-goals (deferred)

- Incremental layout (relayout only the boxes whose style changed).
- Elliptical corner radii (every paint command carries one radius per corner).
- Length offsets from the right / bottom edge in `background-position`.
