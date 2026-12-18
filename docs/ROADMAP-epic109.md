# Roadmap — Epic 109: text and DOM where the WPT failures cluster

Runs after Epic 106. Goal: the failing subtests of the E108-M6 baseline
(`tests/wpt/baseline/`) that sit in a few behaviors, each fixed once in the
shared code. Picked by failing subtests per test, from the baseline.

## Where it stands (E108-M6 baseline)

| Cluster | List | Failing subtests |
|---|---|---|
| `innerText` ignores `white-space` and `display` (`innertext-with-white-spaces` × 12 variants, `getter`) | `html_basic` | ~700 |
| `MutationObserver` records, `textContent`, `createProcessingInstruction` | `dom_basic` | ~120 |
| `minmax()` / `calc()` serialization of angles, times, numbers | `css_css-values` | ~200 |
| `line-break: loose` for CJ characters | `css_css-text` | ~180 |
| Joining paragraphs of different `white-space` on delete (`editing/other/join-*`) | `editing` (testdriver) | ~7,800 |

## Milestones

| # | What | Where | Done when | |
|---|---|---|---|---|
| **E109-M1** | `innerText`: the rendered text collection steps over the styles scripts see (`white-space`, `display`, `visibility`, `text-transform`; required line breaks; collapsible spaces trimmed at line ends). | `js/src/dom/members.rs` | `inner_text_follows_the_styles`; `html_basic` 2,132 → 2,720 subtests, no loss | ✅ |
| **E109-M2** | DOM: `MutationObserver` records — `oldValue` and the siblings a removed node had (the document's journal, `starfish_dom::Change`), a moved node's removal record, `attributeFilter`, the checks of `observe()`, the observer as `this`, `Range` removals. | `dom/src/lib.rs`, `js/src/dom/observer.rs`, `range.rs` | `mutation_records_carry_old_values_and_siblings`; `dom_basic` 1,276 → 1,346 subtests, no loss. Left: `Attr.value`, namespaced attributes, processing instructions (no node kind), `extractContents` of partial text | ✅ |
| **E109-M3** | CSS values: the specified value of `calc()` / `min()` / `max()` / `clamp()` (CSS Values §10.10–10.13: canonical units, terms added up and sorted, comparisons of one unit decided, type checks), in `el.style`; angles take math functions. | `css/src/math.rs` (new), `js/src/dom/style.rs`, `style/src/properties.rs` | `math_functions_simplify_and_serialize`; `css_css-values` 717 → 878, `css_css-logical` 411 → 423 subtests; reftests of images, transforms, values, color, backgrounds unchanged. One subtest lost: `max(1mm, 2mm)` as a used value rounds to `7.55905px` (the specified `calc(7.559055px)` has six decimals) | ✅ |
| **E109-M4** | `line-break` (computed, inherited); `loose` lets small kana, `ー`, iteration marks and centered punctuation start a line (CSS Text 3 §5.3). PO / PR for ja / zh left out. | `style` (computed, properties, serialize), `layout/src/inline.rs` | `cjk_kinsoku_closing_and_opening_punctuation`; `css_css-text` 588 → 797 subtests (cj / cpm / iteration-loose all pass), reftests 338 unchanged | ✅ |
| **E109-M5** | Editing joins: Backspace / Delete across blocks moves only the right paragraph's first line (to a `<br>`, a preserved newline or a nested block); its computed `white-space` is kept on a `<span>` (or the one inline element) when it differs (not for `<pre>`); white space between blocks is skipped. | `dom/src/editing.rs` (`first_line`, `joined_blocks`, `apply_with`), `paint/src/editing.rs` | `a_join_takes_the_first_line_and_keeps_its_white_space`; testdriver `editing` 817 → ~6,430 subtests, no loss; `input-events`, `selection` unchanged | ✅ |
| **E109-M6** | Integration: each milestone reran the lists it touched against the E108-M6 baseline (numbers in its row); HANDOFF. | docs | html_basic 2,132 → 2,720, dom_basic 1,276 → 1,346, css_css-values 717 → 878, css_css-logical 411 → 423, css_css-text 588 → 797, testdriver editing 817 → ~6,430 subtests; one subtest lost (M3 rounding) | ✅ |

Common done-when (every milestone): `check.sh` (default and minimal tests,
clippy, golden, smoke); the lists the milestone touches lose no test.


**Epic 109 complete.**
