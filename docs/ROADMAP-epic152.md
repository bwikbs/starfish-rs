# Roadmap — Epic 152: web fonts as sites serve them

Runs after Epics 145 (security of the network), 149 (fonts, dark pages) and 151.
Sites serve their fonts as WOFF2, cut into slices by `unicode-range`; the engine read
plain TrueType and OpenType only, so nearly every site showed a fallback font, and
icon fonts showed boxes.

## What is guaranteed now

- A font is asked for with CORS, under `font-src` of the policy of its document, by
  `starfish_net::fetch` (Epic 145). A font a page preloads falls under `font-src`, too.
- Whatever is in a font file: it is unpacked to at most 128 MB and, over 1 MB, to at
  most 100 times its size, and all counts and offsets in it are checked. A font with a
  glyph that would take too long to draw is not used. A font that is refused is as
  none: the next source or family is.
- A compressed body unpacks to at most 16 times the limit on a body (Epic 152-M6).
- A document sees its own faces only, not those of its frames.
- The `minimal` build has no Brotli and no WOFF.

## Milestones

| Milestone | What | Where | ✅ |
|---|---|---|---|
| **E152-M1** | WOFF and WOFF2 with transformed tables and collections; `format()` and `tech()`; URLs from the sheet they are in; letters made bold where a family has no bold face, `font-synthesis-weight`; glyphs of variable fonts with more than 32 variations (Roboto Flex). | `paint/src/{woff,font,glyph}.rs`, `css/src/parser.rs` | ✅ |
| **E152-M2** | Hostile files. | `paint/src/{woff,sane}.rs` | ✅ |
| **E152-M3** | Each document has its faces; a file is loaded when text needs it, all of a layout together, and is unpacked once for all pages. `rel=preload as=font`. `fontStretch` of a canvas. | `paint/src/web_font.rs`, `js/src/dom/{resource,canvas}.rs`, `layout/src/measure.rs` | ✅ |
| **E152-M4** | `FontFace`, `document.fonts`; the descriptors of an `@font-face` as scripts read and write them. | `js/src/dom/fonts.{js,rs}`, `js/src/dom/{style,sheets}.rs` | ✅ |
| **E152-M5** | Giant boxes with a border and a gradient; the caret and arrows of fields in a dark scheme. | `paint/src/{raster,display}.rs` | ✅ |
| **E152-M6** | `Content-Encoding: br`. | `net/src/http.rs` | ✅ |

One new dependency, `brotli-decompressor`, behind the
feature `web-fonts`, and `brotli` of starfish-net. `miniz_oxide` was in the tree.

## Where it stands

The 83 testharness files of `css-font-loading` and `css-fonts` that concern it: 15 → 35
pass, 2965 → 3172 subtests. Two files have fewer passes, 10 subtests: a `font-stretch`
or `font-variation-settings` made of `sign()` or `sibling-index()` was taken before and
did nothing; it is not valid now. Of the reftests that passed (8,224) none is lost.

Twelve sites (Google Fonts, Font Awesome, Bootstrap Icons, Inter, Geist, Kakao Tech,
Tailwind CSS, Naver D2, Pretendard, Astro, Svelte, Wikipedia) show their fonts and icons,
as Chrome does in the ten there was a picture of; Font Awesome's own page has faults in its
layout, on main too. The nine that were timed take as long as before.

`mutated_files_do_no_harm` (paint/src/woff.rs) breaks files at random; with
`FONT_FILES="a.woff2 b.ttf" FONT_ROUNDS=600` it takes real ones. 66,000 files made from
22 fonts did no harm; the slowest took 16 ms.

Example: `docs/examples/e152.html`.

## Left

- The loader is synchronous, so `font-display` has nothing to choose: a font is there when
  its text is first shown, or it failed.
- `document.fonts` is told of fonts that text put in later needs when a page asks for
  `ready` or `load()` the next time (`fonts.js`).
- `local()` with a full name is compared with the PostScript name without its marks.
- `calc()` in the range of a descriptor; `cssRules[0].style.src`.
- Colour fonts with `COLR` or `SVG` tables, `font-palette`.
