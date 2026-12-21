# Roadmap — Epic 114: form control state

Runs after Epic 113. The E108-M5 backlog item "form state apart from the
attributes" (`docs/design/E108-M5.md`): a control's value, checkedness and
an option's selectedness were its `value` / `checked` / `selected`
attributes, so `defaultValue` / `defaultChecked` / `defaultSelected` moved
with the user's typing and picks, `form.reset()` had nothing to go back to,
`selectedIndex` could not be `-1`, and no value was sanitized for its type.
The largest failing cluster of the default build that is left (the
WebCrypto lists are behind a feature).

## Where it stands

Measured at `d46a24609` (after Epic 113), the form tests of the lists that
hold them (`html/semantics/forms/` in `testharness/html_basic`,
`testdriver/html_forms`, `testharness/html_textfieldselection`):

| Area | Passing subtests |
|---|---|
| `html_basic` `the-select-element` (`selected-index` 0/13, `select-selectedOptions*`, `inserted-or-removed`, `option-selectedness-script-mutation`, `select-ask-for-reset`, `common-HTMLOptionsCollection`) | 26 / 83 |
| `html_basic` `the-option-element` (`option-selected` dirtiness, namespaced `label` / `value`, `option-text-recurse`) | 87 / 97 |
| `html_basic` `the-input-element` (`number` 16/34, `range` 15/25, `range-2`, `telephone`, `password`, `url`, `clone`, `input-value-invalidstateerr`) | 70 / 117 |
| `html_basic` `attributes-common-to-form-controls` (`dirname`), `form-submission-0`, button, textarea | 0 / 15 |
| `html_forms` (testdriver) `the-input-element` (change events, radio focus and arrow keys, `:active` on blur, `maxlength` on numbers) | 19 / 50 |
| `html_forms` `input-change-event-properties` | 2 / 11 |
| `html_forms` `the-select-element` (most of it the customizable select — not this epic) | 11 / 133 |
| All of them | 934 / 1,244 |

## Design (E114-M1)

The state is on the element: `Element::state: Option<Box<ControlState>>`
(`dom/src/forms.rs`), `None` while the control follows its attributes.
Being part of the node, `Document::changed_since` / `copy_from` (E103) see
it change — the incremental frames and the scripts' styles stay right with
no new invalidation — and a copy of the document carries it. It is not an
attribute: nothing serializes it, no mutation record is made, and the
setters bump the mutation version only.

```rust
pub struct ControlState {
    pub value: Option<String>,   // the dirty value (input in mode "value", textarea)
    pub checked: Option<bool>,   // the dirty checkedness (checkbox, radio)
    pub selected: Option<bool>,  // an option's selectedness when it is not its attribute's
    pub dirty_selected: bool,    // an option's dirtiness
    pub indeterminate: bool,     // input.indeterminate
}
```

Every reader asks the `Document` (never the three attributes):

| Function | File | Readers switched in M1 |
|---|---|---|
| `control_value(id)` / `set_control_value` | `forms.rs` (sanitized by `sanitize.rs`) | layout (text inputs, textarea, range), paint (typing, submission), `:placeholder-shown` and the validity pseudos, `FormData`, the accessibility tree, `.value` |
| `checkedness(id)` / `set_checkedness` (unchecks the radio group) / `radio_group(id)` | `forms.rs` | layout, paint activation and its undo, `:checked`, submission, `FormData`, the accessibility tree, `.checked` |
| `indeterminate` / `set_indeterminate`, `reset_control`, `input_kind`, `update_control_state` | `forms.rs` | — (M3) |
| `select_options`, `option_select`, `selected_options`, `selectedness` / `set_selectedness`, `option_value`, `option_text`, `select_value`, `select_is_list` | `select.rs` | layout (closed drop-down, list box rows), the popup's pick, submission, `FormData`, the accessibility tree, `options.js` (`selectedIndex`, `value`, `selectedOptions`, `option.selected`) |

M1 is behaviour-neutral on the pages it was checked on (61 of
`docs/examples/` byte-identical; `e86` differs between two runs of the old
binary too): a control with no state reads its attributes as before. What
changed: the user's typing and picks, `.value`, `.checked` and
`option.selected` no longer write the attributes; a `<textarea>`'s `.value`
no longer replaces its text; a clone of an `<input>` / `<textarea>` gets
its value and checkedness (the cloning steps, `forms::cloned_state`: the
attributes used to carry them); the script view of a `<select>` moved from
`interfaces.js` to `js/src/dom/options.js` (natives in `options.rs`).
Tests that checked an attribute for the current state now check the state.

## Milestones

| # | What | Files (owned) | Check | Status |
|---|---|---|---|---|
| **E114-M1** | Plan; the control state and the readers above on it. | `dom/src/{forms,select,sanitize}.rs`, `Element::state`, the readers, `js/src/dom/options.{rs,js}` | `cargo test --workspace`; `forms.rs` / `select.rs` `e114_tests`; golden and examples unchanged; the three lists: 954 / 1,260 form subtests (+20: `clone`, `option-*`), no loss | ✅ |
| **E114-M2** | Option selectedness by the spec (HTML §4.10.10, §4.10.7): selectedness kept on each option (so `:checked` reads it with no fallback: drop the M1 shortcut in `matching.rs`), dirtiness, the selectedness setting algorithm ("ask for a reset") when options are inserted or removed, the `selected` attribute changes on a non-dirty option, or `multiple` / `size` change; the display size; `selectedIndex` `-1`; `HTMLOptionsCollection` (`length` setter, `add`, `remove`, indexed setter, `namedItem`), `select.add` / `remove` / `item` / `namedItem`, `option.index`, `label` / `value` / `text` (namespaced attributes, `option-text-recurse`), `defaultSelected` apart from `selected`, the reset algorithm of a select; a `required` select's value; `FormData` and submission give every selected option of a `<select multiple>`. | `dom/src/select.rs`, `js/src/dom/options.{rs,js}`, `paint/src/select.rs`, `js/src/dom/formdata.rs`, `style/src/matching.rs` (the `Checked` option arm and `control_value`), `style/src/cascade.rs`; in `dom/src/lib.rs` only one call per mutation function into `select.rs` | `html_basic` `the-select-element` 26 → ≥ 70 / 83, `the-option-element` 87 → ≥ 95 / 97; no loss. Measured: `the-select-element` 26 → 74 / 83, `the-option-element` 89 → 97 / 97; the three lists 954 → 1,009 / 1,260 form subtests; lost: 2 `html_forms` `select-mouse-behavior` "Clicking the label" subtests (the subtest before now gets past `:checked` and opens the native popup, which then takes the label click; customizable select, not this epic) | ✅ |
| **E114-M3** | Values by the spec (HTML §4.10.5): the value modes (value, default, default/on — `"on"` —, filename — `C:\fakepath\…`, `InvalidStateError` when a script sets it), the value sanitization algorithm of every type (`sanitize.rs`: line breaks out of text / search / tel / url / password, trimmed email list, valid floats for number, range clamped and stepped with its default the middle, lowercase `#rrggbb` colors, valid date / month / week / time / datetime-local strings), a type change (the dirty value goes to the attribute when the mode leaves "value", sanitized again), `defaultValue` / `defaultChecked` reflecting with the dirty flags, `.value` setting the selection to the end, `form.reset()` and the reset algorithm of every control (with a `reset` event), `indeterminate` on the state and `:indeterminate` (parsed in `css`), the `dirname` submission entry. | `dom/src/{sanitize,forms}.rs`, `js/src/dom/node.rs` (the `value` / `checked` accessors), `js/src/dom/html.{rs,js}`, `css/src/selector.rs` (`:indeterminate`), `style/src/matching.rs` (the `Indeterminate` arm only); in `dom/src/lib.rs` only `set_attribute`'s `type` case, one call into `forms.rs` | `html_basic` `the-input-element` 70 → ≥ 105 / 117, `attributes-common-to-form-controls` and `form-submission-0` pass; no loss. Measured against M1: `html_basic` `the-input-element` 72 → 115 / 117 (left: `input-width` / `input-height`, not values), `html_forms` `the-input-element` 19 → 21 / 50, the three lists 954 → 999 / 1,260, no loss; `dirname` (0 / 10) and `form-submission-0` (0 / 3) need `formdata.rs` / `paint/src/lib.rs` (reported) | ✅ |
| **E114-M4** | The user's side (testdriver): `input` / `change` events as Chrome fires them (`input-change-event-properties`: `inputType`, `data`, `isComposing`; a change when the value went back to what it was on focus and is set again, `change-to-empty-value`, `defaultValue-clobbering`), the radio group with the keyboard (Tab enters the group at its checked radio or its first, arrows move and check, disabled radios skipped, tree order), `:active` leaving a checkbox / radio on blur, `maxlength` not applying to numbers, number typing rejecting a second sign after `e`, the value shown after `setValue`. | `engine/src/shell.rs`, `paint/src/lib.rs` (the input functions), `paint/src/textsel.rs` | `html_forms` `the-input-element` 19 → ≥ 35 / 50, `input-change-event-properties` 2 → ≥ 9 / 11; no loss. Measured: `the-input-element` 41 / 50, `input-change-event-properties` 10 / 11, `the-textarea-element` 2 / 2 (+1); the three lists 985 / 1,260 form subtests (+31 on M1), no loss there nor in the testdriver lists `editing`, `html_interaction`, `input-events`, `uievents`, `dom_events`, `shadow-dom`, `css_selectors`, `selection`, `html_interactive-elements`, `accessibility` | ✅ |
| **E114-M5** | Integration: the three lists against M1's numbers and `tests/wpt/baseline/`; `docs/examples/e114.html` (typed, picked, reset); bench; HANDOFF. | docs | all lists of `html` and `dom` with no loss | ⬜ |

## Rules for M2–M4

- Each milestone edits only the files it owns (above). A change another
  milestone's files need is reported, not made.
- Tests go at the end of an owned file, in `#[cfg(test)] mod e114_tests`
  (or the existing one); WPT counts in the commit's roadmap row.
- The readers go through the M1 functions; a new reader of the three
  attributes for the current state is a bug.

## Not in this epic

- The customizable select (`appearance: base-select`, `::picker(select)`,
  `<selectedcontent>`, `showPicker()`): most of `html_forms`
  `the-select-element`.
- Form restoration on history traversal (`selectedcontent-restore`,
  `select-restore-invalid-option`).
- Drag and drop (`html/editing/dnd`), media elements.
