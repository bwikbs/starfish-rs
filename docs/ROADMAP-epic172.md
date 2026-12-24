# Roadmap — Epic 172: `Intl` in forty languages

theverge's page was made again in the browser: its scripts get today's date with `Intl.DateTimeFormat('en-CA')`, which
gives `2026-12-24` in browsers and gave `12/24/2026` here. `Intl` knew nine locales; all others were English.

| Milestone | What | Where | ✅ |
|---|---|---|---|
| **E172-M1** | 40 languages and 28 regions (`en-CA`, `es-MX`, `pt-PT`, …): plural forms, Arabic and Bengali digits, the Buddhist year in Thai, Indian grouping, names of days and months by where they stand. | `tools/intl/`, `crates/js/build.rs`, `crates/js/src/intl/` | ✅ |
| **E172-M2** | Text is sorted by the alphabet of the language: `å` after `z` in Swedish, `ch` after `h` in Czech, Cyrillic first in Russian. | `crates/js/src/intl/collate.rs` | ✅ |
| **E172-M3** | `Date.prototype.toString` ends with the name of the time zone. The offset it writes is that of the time also near a change of the clock. | `crates/js/src/intl/zone.rs`, `third_party/boa_engine/src/builtins/date/` | ✅ |

## The files

`python3 tools/intl/locales.py` asks the installed Chrome and writes `crates/js/src/intl/*.json`; each file holds what
differs from its parent (`en-AU` from `en-GB` from `en`). `build.rs` deflates them. To add a language: its name in
`locales.py`, its plurals in `plural` of `intl.js`, its letters in `OWN` of `collate.rs`. The binary has grown by 0.3 MB.

## Measured

The same random calls in Chrome and here, over all 68 locales, calls that differ:

| | calls | differ |
|---|---|---|
| `NumberFormat` | 3,000 | 53 |
| `DateTimeFormat` | 3,000 | 173 |
| `DateTimeFormat`, ranges | 750 | 302 |
| `RelativeTimeFormat`, `PluralRules` | 1,600 | 0 |
| `ListFormat`, `Collator` | 3,750 | 3 |

Six usual ways to write a date or time in 35 locales: all 210 the same. The plurals of 40 languages for 1,300 numbers
each: all the same.

theverge: the 11 errors of React are gone (four loads; the build before had them in each of three). What is left are
129 warnings on `indexedDB`.

## Not done

- Ranges of dates write a month or year twice that both ends share (`4–5 de abril`), as before.
- An era with other than a whole date; `month: 'narrow'` with a weekday; an hour alone with a zone (`07 h GMT+0`).
- Names of zones other than the usual ones: `GMT-03:00`, not `Brasilia Standard Time`.
- Persian (its calendar), Serbian in Latin letters, and the other languages Chrome has.
