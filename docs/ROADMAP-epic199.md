# Roadmap — Epic 199: the tests that were switched off

The WPT lists come from the C++ engine, and what failed there was switched off in them (`# [auto-fail:…]`). Much of it
passes here, so a change that broke it was not seen.

| Milestone | What | Where | ✅ |
|---|---|---|---|
| **E199-M1** | Every test switched off as failing was run: 4,731 of testharness (twice, with the same result), 17,372 reftests, 226 crashtests. The 10,043 that pass are on again: 1,271, 8,546 and 226. | `tests/wpt/lists/` | ✅ |
| **E199-M2** | A baseline of all lists. | `tests/wpt/baseline/` | ✅ |

WPT: 25,011 of 26,718 (testharness 5,262 of 6,191 and so on, see the report); every test that passed before still does.
All lists take 41 minutes now, 22 before.

No code changed. The pass rate has another denominator now: do not compare it with the one of an earlier epic.

## Not done

- A test that fails stays off, also where most of its subtests pass (some 1,100 testharness tests fail by one or two).
- `[vacuous-pass:…]` tests stay off: they pass without what they test.
- Where the reftests fail most: `css-grid` (754), `html` (669), `css-writing-modes` (621), `css-text` (581), `CSS2` (404),
  `css-break` (382).
