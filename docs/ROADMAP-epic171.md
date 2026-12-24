# Roadmap — Epic 171: heavy sites

On airbnb, wired, chosun and theverge the thread of the page was busy for tens of seconds. A good part of it was ours,
not the sites'.

| Milestone | What | Where | ✅ |
|---|---|---|---|
| **E171-M1** | `insertRule` and `deleteRule` change one piece of the sheet's text. All rules were written again for each. | `crates/dom/src/sheet_text.rs`, `crates/js/src/dom/sheets.{js,rs}` | ✅ |
| **E171-M2** | The text of a sheet is read into rules in Rust; `document.styleSheets` and `cssRules` look at the document again only when it changed. | `crates/js/src/dom/sheet_scan.rs` | ✅ |
| **E171-M3** | `el.style`: what a declaration is kept as is remembered, and so is the `style` attribute written last. | `crates/js/src/dom/style.rs`, `crates/style/src/shorthands.rs` | ✅ |
| **E171-M4** | The `@import`s of a sheet load at once. | `crates/paint/src/lib.rs` | ✅ |
| **E171-M5** | A selector is filed under the rarest class of its subject, not the first: `.dir.a1`, `.dir.a2`, … were all tried for each `.dir`. | `crates/style/src/rule_index.rs` | ✅ |

## Measured

| | before | after | Chrome |
|---|---|---|---|
| 2,000 × `insertRule` | 2,969 ms | 121 ms | 3–20 ms |
| 500 × `insertRule` in one `@media` | 572 ms | 228 ms | 0–3 ms |
| 5,000 rules read | 387 ms | 95 ms | 7 ms |
| 479 properties set one by one | 568 ms | 171 ms | 9 ms |
| 3,000 × `style.left` with 457 others | 6,148 ms | 656 ms | 4 ms |
| airbnb's page without scripts (20,000 selectors): first render; a change | 6,965; 1,502 ms | 199; 35 ms | – |

Processor time to load, two runs each: airbnb 8.1 → 3.8 s (it did not answer before when served), wired 62 → 34 s,
chosun 18.6 → 17.6 s. theverge: no difference beyond that between runs.

## Not done

- What is left on these sites is spread: running scripts 20–30 %, waiting for the network 20–45 %, the collector 10 %,
  parsing and compiling 8–15 %. Compiling a function when it is first called would be next.
- A change inside `@media` writes that whole rule again; one in an adopted sheet the whole sheet.
- `insertRule` and then a layout, by turns: all sheets are parsed again each time (7 ms with 2,000 rules; Chrome 1 ms).
- `Intl` knows nine locales. `en-CA`, which scripts use to get `2026-12-24`, gives `12/24/2026`: theverge's React says so.
  `Date.prototype.toString` has no `(Korean Standard Time)`.
