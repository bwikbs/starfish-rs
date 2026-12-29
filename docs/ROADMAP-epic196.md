# Roadmap — Epic 196: constraint validation

A form took values it should refuse: `pattern` was compared letter by letter and ignored when it was a real pattern,
`step`, `minlength` and `maxlength` were not looked at, nor the limits of dates and times, and any text with an `@` was an
e-mail address.

| Milestone | What | Where | ✅ |
|---|---|---|---|
| **E196-M1** | All flags of `validity`, by the spec: `pattern` is a regular expression, limits and steps count for dates, months, weeks and times too, the length of what the user typed. `:valid`, `:invalid`, `:in-range` and `:out-of-range` go by the same, and by `setCustomValidity()`. Read-only and disabled controls and those in a `<datalist>` are left out. | `crates/style/src/validity.rs`, `input_number` in `crates/dom/src/sanitize.rs` | ✅ |
| **E196-M2** | `validationMessage` says what is wrong, in English. `validity` is one live `ValidityState`. | `crates/js/src/dom/node.rs`, `html.js` | ✅ |
| **E196-M3** | `.value` and the form that is sent have what the user typed as the type wants it: without spaces around an e-mail address, and nothing for `1e` in a number, which is `badInput`. The field still shows it as typed. | `Document::api_value` in `crates/dom/src/forms.rs` | ✅ |

The style crate uses `regress`, the regular expression engine the scripts have, so it is no new dependency of the build.

WPT: the tests of `html/semantics/forms/constraints` were in no list; `testdriver/html_constraints.res` has 28 of them, of which
6 passed before and 25 do now. The tests that were in a list: 14,781 → 14,784 of 16,544.

## Not done

- A pattern that backtracks without end hangs the page, as it does in a script (`infinite_backtracking.tentative`).
- No bubble with the message is shown when a form is refused; the first control gets the focus.
- A step under about 1e-9 of the value is not told from rounding.
