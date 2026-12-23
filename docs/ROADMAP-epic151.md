# Roadmap — Epic 151: layout faults that real sites show

Runs after Epic 148 and 139, beside Epics 145 to 150. Two sources: faults the
review of #28 named, and a comparison of public sites (documentation, news,
shops, blogs; English, Korean, Japanese) with headless Chrome at 1200px and
390px.

How sites were compared: Chrome loads a page and gives its DOM as it is after
the scripts ran. That snapshot, without its scripts and with one font for all
text, goes through both engines, and the box of every element is compared. So
what differs is a fault of parsing, cascade or layout, not a font or a script
that does not run. The snapshots are not in the repository.

## Where it stands

| Cause | Seen on | |
|---|---|---|
| `floor()` of what a width rounds to; one width for all lines of a word; `text-indent`, `min-width`, `max-width` left out of shrink-to-fit widths | card grids, daum.net, yahoo.co.jp, vuejs.org | M1, M7, M17 |
| what was in a `@media` in a `@layer` was dropped; `::backdrop` in a list dropped the rule; `var()` of a registered property ignored its fallback | all sites with Tailwind 4 (tailwindcss.com, nodejs.org) | M16, M10, M6 |
| the `media` of a `<link>` or `<style>` was not read; no `or`, no `calc()` in media queries | MDN, npr.org, books made with mdBook | M5 |
| the styles in a `<noscript>` applied; `innerHTML` of a `<script>` was escaped | css-tricks.com, wordpress.org, Wikipedia, any page with templates in a `<script>` | M13 |
| `@container` knew only `min-` and `max-` in px, and the nearest container | ikea.com, css-tricks.com, npr.org | M21 |
| a clearfix with `display: table` did not clear floats that fill the row | naver.com, Bootstrap 3 | M14 |
| a `<dt>` in an inner list closed the outer item; `fit-content(30%)` | every API page made with Sphinx | M12, M4 |
| the height of lines without a doctype | news.ycombinator.com | M15 |
| `word-break: keep-all` never broke at U+3000 | yna.co.kr | M11 |
| `env()` in `max()`; grid tracks aligned to the middle of a narrow grid; legends in a grid; icon buttons; commas in `srcset` | apple.com, bbc.com, ikea.com, naver.com | M9, M19, M18, M8, M20 |
| no `Range.getClientRects()`; no number for `<li><details>` | editors, tooltips | M3, M2 |

29 sites at two widths, 58 pages with 163,916 elements (one site refused its style
sheets, one showed an empty page and one refused Chrome; they are left out). Boxes
that are not `inline` and more than 1.5px wider, narrower, higher or lower than in
Chrome: 13,697 before, 7,577 after; 3,373 of these are one page of MDN, which keeps
15px for a scrollbar. Of the 54 pages below 20,000px, 24 were as high as in Chrome
within 2px, 32 are now. (Before: main at cc4351a25. After: before the last fixes of
M2, M8, M17 and M19, which a second comparison without the network found.)

## Design

- **M1** `inline::slack(room)`: 1/64px, or a millionth of the room where that is
  more: what counts as rounding for grid repetitions, columns, flex lines,
  floats and textareas. The width probe adds the box's own edges.
- **M3** `layout/src/fragments.rs`: `TextCursor`, which matches text fragments
  with the characters of Text nodes, comes from the painter's selection.
  `Contents` finds a set of elements and parts of texts in one walk over the
  boxes, leaving out the elements that are not in the range.
- **M5** `MediaFeature` has `All`, `Any` and `Not`; `media::known` evaluates them
  with "not known" as a third value. `Stylesheet::media` is the query of the
  sheet's element; `active_rules` gives nothing when it does not match.
- **M6** `style/src/custom.rs`: `CustomProps` is the map of an element's custom
  properties with what `@property` says. The map for the children is made once,
  and is the one the element started with when it declared nothing inherited.
- **M12** `auto_close_for` walks up to a special element, as the standard does.
- **M13** `parse_without_scripts` is for documents that run none: a build without
  the feature `js`, and a frame whose `sandbox` lacks `allow-scripts`.
- **M15** `Aligner`: in quirks mode a box counts on a line only with text of its
  own there; a `<br>` is text of the block.
- **M16** The parser gives every run of rules in nested at-rules its place: the
  conditions around it and its layer (`Place`). A layer in another is before
  the rules that one has itself. `active_sheets` merges the order of all sheets.
- **M17** While a max-content width is measured (`LayoutCache::at_max`) lines do
  not wrap at a `max-width`; `contribution` limits what comes out.
- **M21** The condition of a `@container` is a `MediaFeature`, evaluated with the
  container for the window. Containers are linked to the one around them.

The review found what main had right and the first version had not; since then a space
between two images is text also without a doctype (M15), a custom property is
substituted where it is declared (M6), `::backdrop` in `:is()` matches nothing (M10),
tables start without `text-indent` (M7), and `@container`, `@import` and conditions
that do not hold keep their place among layers (M16). `@container` may be nested in
rules and in one another, with several names (M21).

## Milestones

| # | What | Check | Status |
|---|---|---|---|
| **E151-M1** | Rounding in grids, columns, floats, flex lines, textareas; long words. | `parts_of_a_whole_fit_in_it`, `a_long_word_fills_each_line` | ✅ |
| **E151-M2** | The number of an item that starts with `<details>` or with blocks without a line. | `an_item_that_starts_with_details_has_a_number` | ✅ |
| **E151-M3** | `Range.getClientRects()`, `getBoundingClientRect()`. | `a_range_has_rects` | ✅ |
| **E151-M4** | `fit-content(<percentage>)`. | `content_tracks_grow_to_their_limits` | ✅ |
| **E151-M5** | `media` attributes, media conditions. | `conditions_and_math`, `a_sheet_for_print_does_not_apply` | ✅ |
| **E151-M6** | `@property`: `inherits: false`, no initial value. | `property_initial_value_fallback` | ✅ |
| **E151-M7** | `text-indent` in shrink-to-fit widths. | `a_shrunk_box_holds_its_indent` | ✅ |
| **E151-M8** | Buttons with an icon; `<svg>` flex items. | `icons_in_buttons_and_flex_boxes` | ✅ |
| **E151-M9** | `env()` inside of functions. | `env_resolves_to_fallback` | ✅ |
| **E151-M10** | Pseudo-elements without a box. | `a_pseudo_element_without_a_box_is_valid` | ✅ |
| **E151-M11** | `word-break: keep-all`. | `cjk_keep_all_wraps_korean_only_at_spaces` | ✅ |
| **E151-M12** | Items of a list in an item. | `items_of_a_list_in_an_item_stay_there` | ✅ |
| **E151-M13** | `<noscript>`, `innerHTML` of raw text. | `noscript_and_script_hold_text`, `noscript_holds_elements_without_scripts` | ✅ |
| **E151-M14** | A clearfix below full rows. | `a_table_that_clears_is_below_full_width_floats` | ✅ |
| **E151-M15** | Line heights in quirks mode. | `lines_without_a_doctype_hold_what_is_on_them` | ✅ |
| **E151-M16** | Layers and conditions in one another. | `at_rules_in_layers_and_layers_in_them`, `layers_hold_conditions_and_span_sheets` | ✅ |
| **E151-M17** | `min-width`, `max-width` in shrink-to-fit widths. | `a_shrunk_box_holds_the_limits_of_a_block` | ✅ |
| **E151-M18** | Fieldsets in grid and flex containers. | `a_fieldset_in_a_container_has_room_for_its_legend` | ✅ |
| **E151-M19** | Grid tracks that overflow. | `columns_overflow_where_they_are_justified` | ✅ |
| **E151-M20** | `srcset`, `sizes`. | `commas_in_urls_and_math_in_sizes` | ✅ |
| **E151-M21** | Conditions and names of `@container`. | `container_conditions_are_those_of_media` | ✅ |
| **E151-M22** | Integration. | docs | ✅ |

## Left

Found on sites, by how much it shows:

- **Fonts** (Epic 149; done in Epic 158): `sans-serif` and `system-ui` are the bundled DejaVu Sans,
  about a tenth wider than what Chrome takes from the system. That is the largest
  difference left on most sites.
- **Container queries in what scripts measure** (css-tricks.com, ikea.com,
  npr.org): the styles and boxes `getBoundingClientRect` and `getComputedStyle`
  read are those without any `@container`; the picture is right. A second cascade
  and layout for each measurement costs too much without an incremental one.
- Images of `content: url()` and `list-style-image` have no size in what scripts
  measure, either.
- `content: url()` on an element: Chrome shows the image in place of an `<img>`,
  `<input type=image>` without `src`, `<video>` and any other element, but not of
  a `<button>`, text field or `<canvas>`; a gradient, too. Here only pseudo-elements
  have it, and there text after an image drops the image.
- An `<img>` that fails to load shows nothing here, its `alt` text in Chrome.
- An inline element without content has no rectangle (`<a id=x></a>`): Chrome
  gives it the place on the line. Scripts that follow anchors see 0.
- `getComputedStyle` gives `auto` for `top`, `left`, `right`, `bottom` of
  positioned boxes, where Chrome gives the used length.
- `text-box: trim-both` (github.com), `justify-self` on blocks (react.dev), the
  unit `lh` (tailwindcss.com), `hyphens: auto` (docs.python.org),
  `scrollbar-gutter: stable` (MDN: 15px).
- An outside marker of an item that starts with a flex box, table or list is not
  shown; that in a first block with `overflow: hidden` is cut off.
- `@container` rules on pseudo-elements, `style()` queries, `em` as the font size
  of the container.
- Inline-blocks of `calc(100% / 7)` in boxes above 200,000px.
- `<noscript>` holds text also in the documents of `DOMParser`, which run no scripts.
- Percentages in the width of a `display: table-caption` alone in a shrunk box
  (`caption-cyclic-percentage.html`: one subtest passed before because the block
  beside it was as wrong).
- Blocks nested thousands deep take quadratic time (160 kB of `@layer {` in one another:
  12s; `@media`: as long as before this epic). No site has them.
- `width` in a `@container` and `cqw` are those of the inline axis, also where the
  container has vertical text.
- Without a doctype, lines with small text beside larger text are less high than in
  Chrome (news.ycombinator.com at 390px: three lines of a title are 56px for 58).
- An `<img>` in a link that is a flex item shrinks below its `width` (github.com,
  avatars: 27 for 32); guess: the percentage `max-width` in the automatic minimum.
- Columns in columns with floats take exponential time (older than this epic).

Guess of the order for a next epic, by sites reached for the work: `alt` text and
rectangles of empty inline elements (small, many sites); used `top` and `left`
(small); `scrollbar-gutter`, `text-box`, `lh` and `justify-self` on blocks (small,
one site each); `content: url()` on elements (medium); container queries in
measurements (large, needs incremental layout).
