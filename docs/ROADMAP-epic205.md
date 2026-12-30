# Roadmap — Epic 205: `@scope` and the order of the cascade

Rules in a `@scope` or a `@container` were applied after all the others, whatever their layer, their specificity and their
place in the sheet. How near a scope begins was not asked, and `revert-layer` went back as far as `revert`.

| Milestone | What | Where | ✅ |
|---|---|---|---|
| **E205-M1** | Each rule carries its scope and its container queries and stays where it is in the sheet, so they count as CSS Cascade 6 §2 says: origin, context, layer, specificity, nearness of the scope, order. Scopes in each other and in style rules, declarations right in a `@scope`, limits, `:scope` and `&`, a `@scope` without a prelude (around its `<style>` or `<link>`), in shadow trees with their host. | `crates/css/src/parser.rs` (`Place`), `in_scope`, `rule_index.rs`, `cascade.rs` | ✅ |
| **E205-M2** | `@import … scope(…)`. | `Import::scope`, `parse_scoped_stylesheet` | ✅ |
| **E205-M3** | `CSSScopeRule.start` and `end`, `CSSNestedDeclarations`; an invalid `@scope` is dropped. | `crates/js/src/dom/sheets.js` | ✅ |
| **E205-M4** | `revert`, `revert-layer` and `revert-rule` go back to what was before the origin, the layer or the rule; also in custom properties, for `all`, and where a `var()` gives the word. | `Before` in `cascade.rs`, `custom.rs` | ✅ |
| **E205-M5** | `@layer` in a style rule. `@font-face`, `@property` and `@counter-style` in a layer or a scope, in the order of the layers. | `Around::Layer`, `by_layer` | ✅ |

WPT: 25,676 of 27,377 → 25,732 of 27,433. 42 testharness tests and 14 reftests that were switched off are on again.

20 changes that a script makes and reads on a page with 1,500 containers: 0.76 s (0.88 s before); without containers the
same 0.63 s.

This also corrects what `ROADMAP-epic204.md` lists as not done: a rule in a `@container` no longer comes after the later ones.
Two unit tests held the old behaviour and were changed: without `:scope` a selector in a `@scope` does not match the root
itself, and a limit is not in the scope.

## Not done

- `revert`, `revert-layer` and `revert-rule` in `@keyframes`, for `content` and in `::part()` rules.
- `revert-rule !important` also goes back to what its own rule says without `!important`.
- `@font-face`, `@property` and `@counter-style` in a `@media` or a `@supports` (as before); the layers of several sheets do not order them.
- `@starting-style` (as before), `CSSStyleRule.cssRules`, `insertRule()` of declarations in a `@scope`.
- `onload` of a `<style>` that imports others.
- `@layer A . A` is taken as `A.A`.
