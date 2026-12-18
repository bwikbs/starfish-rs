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
| **E109-M3** | CSS values: `minmax()` / `calc()` serialization. | `css`, `style` | `css_css-values` up, no loss | ⬜ |
| **E109-M4** | `line-break: loose` (CJ). | `layout` | `css_css-text` up, no loss | ⬜ |
| **E109-M5** | Editing: joining paragraphs of different `white-space`. | `js/src/dom/editing*` | `editing` (testdriver) up, no loss | ⬜ |
| **E109-M6** | Integration: the lists touched, again; docs. | docs | numbers recorded | ⬜ |

Common done-when (every milestone): `check.sh` (default and minimal tests,
clippy, golden, smoke); the lists the milestone touches lose no test.
