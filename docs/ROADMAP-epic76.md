# Roadmap — Epic 76: window shell round 2 (retained page, fragment navigation)

Epic 75 put the page in a window, but every resize / animation frame re-runs the
whole pipeline (parse, scripts, fetches), `#fragment` links reload the page, and
the scrollbar is display-only. This epic fixes those.

Planned for concurrent implementation: M1 is the shared interface (landed
first); M2 (`paint`) and M3 (`cli`) touch disjoint crates and run in parallel;
M4 integrates.

| Milestone | Scope | Crates | Done-when | Status |
|-----------|-------|--------|-----------|--------|
| **E76-M1** | **Fragment targets**: `PageInfo::anchors` — (`id` / `<a name>`, page-space top y) for every laid-out element. | `paint` | anchors returned in layout order (tested) | ✅ |
| **E76-M2** | **Retained page**: `Page::load` runs the width-independent work once (parse, scripts, author sheets, `@font-face`); `Page::render(width, seconds)` re-does only style → layout → paint. `render_page_at_prefs` becomes `load` + `render`, byte-identical. | `paint` | a second `render` performs no document/script work (tested via a counting loader); all existing tests unchanged | ✅ |
| **E76-M3** | **Shell navigation polish**: a link to `#frag` of the current document scrolls to the anchor without reloading; a loaded URL with a fragment starts scrolled to it; Alt+Right goes forward; the scrollbar thumb can be dragged. | `cli` | pure helpers (anchor lookup, same-document test, drag → scroll) unit-tested | ✅ |
| **E76-M4** | **Integration**: the shell holds a `Page` per document, so resize and animation frames no longer re-run scripts or re-fetch. | `cli` | `starfish open` renders through `Page`; `render` PNG byte-identical | ✅ |

## Non-goals (deferred)

- Incremental layout/paint (a render is still a full style → layout → paint).
- DOM event dispatch (`click`, `scroll`, `resize` handlers), `:hover` styling.
- `:target` styling, smooth scrolling.
