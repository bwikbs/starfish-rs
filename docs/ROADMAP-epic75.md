# Roadmap — Epic 75: window shell (draw to a real window)

Until now the only output was a PNG (`starfish render`). This epic adds a live
window: `starfish open <url|path>` shows the page and lets the user scroll it.
The headless pipeline is untouched — the window lives in the `cli` crate and
presents the same `Pixmap` the PNG path produces.

Windowing: `minifb` (X11 backend only; runs under XWayland on Wayland sessions).

| Milestone | Scope | Crates | Done-when | Status |
|-----------|-------|--------|-----------|--------|
| **E75-M1** | **`starfish open`**: open a resizable window, render the page at the window width, present the visible slice (premultiplied RGBA over white → 0RGB); scroll with wheel / arrows / PgUp / PgDn / Space / Home / End; re-render when the width changes; Esc or close quits. | `cli` | `starfish open docs/examples/demo.html` maps a window showing the page; scroll + blit logic unit-tested | ✅ |
| **E75-M2** | **Page info for the shell**: a paint-crate API returning, next to the pixmap, the document `<title>` and the page-space rects of `<a href>` links (resolved URLs). | `paint` | title + link rects returned for a test page (tested) | ✅ |
| **E75-M3** | **Viewport chrome**: an overlay scrollbar thumb for the page scroll, drawn by the shell into the frame buffer; live animation clock (re-render at the elapsed time when the page animates). | `cli` | thumb geometry unit-tested; an animated page advances in the window | ✅ |
| **E75-M4** | **Navigation**: window title from `<title>`; clicking a link loads it; F5 reloads; Alt+Left goes back. | `cli` | clicking a link in the window navigates (hit-test unit-tested) | ⬜ |

## Non-goals (deferred)

- Native Wayland backend, HiDPI scaling of the window surface.
- Incremental relayout/repaint (every change re-runs the full pipeline).
- DOM events (`click`/`hover` dispatch to scripts), text selection, form input.
