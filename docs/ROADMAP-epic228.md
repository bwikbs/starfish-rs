# Roadmap — Epic 228: registered custom properties

CSS Properties and Values API 1. `@property` gave a custom property its initial value and said whether it is inherited (Epics 30 and 151); its `syntax` was hardly looked at, a value stayed the text that was written, nothing was animated by type, and there was no `CSS.registerProperty()`. Of the 109 tests of `css/css-properties-values-api` that were not switched on, 4 pass.

## How

- **A type is known by a property that has it.** A component of a syntax is matched, computed and interpolated by a property that exists and takes just that: `<length-percentage>` by `margin-left`, `<color>` by `color`, `<angle>` by `rotate`, and so on. So the units, `calc()`, the colours and the interpolation are those of the engine.
- **The registry** is that of the sheets with that of the scripts on top (`Document`), read where a full cascade starts (`root_parent_style`). A new registration takes a full cascade.
- **Values are computed** where an element's custom properties are put together (`CustomProps::declared`).

| Milestone | What | Where |
|---|---|---|
| **E228-M1** | The grammar of `syntax`; what matches it; which `@property` rules are valid. | `css`, `style` |
| **E228-M2** | `CSS.registerProperty()`, `CSSPropertyRule`; rules in shadow trees. | `js`, `style`, `dom` |
| **E228-M3** | Computed values, also of initial ones; what is invalid at computed-value time; cycles through `em`, `lh` and the like. | `style` |
| **E228-M4** | Animations and transitions by type. | `style`, `js` |

## Notes

- A custom property has its colours as written now (`red`, not `rgb(255, 0, 0)`), and the names of functions in their case; they are read as colours where a `var()` puts them into another property.
- A value in units of the font cannot be known before the font is, and the font may be in terms of it. So the types are applied up to three times (`Stage`): before the font, with what is in its units marked as a cycle; with the font, for `line-height`; and with both. A page where nothing with a type is in such units has the first alone.
- What `CSS.registerProperty()` was given is a sheet after all others, which has `@property` rules alone. What restyles for a changed sheet does for a registration.
- `all` in `transition-property` is for custom properties with a type as well, and for the others with `allow-discrete`.
- Found on the way: an animation of a property that is not inherited did not reach the element's own declarations that are in terms of it.

WPT: 30,894 of 32,498 → 30,986 of 32,595. 97 tests were switched on (94 testharness, 3 reftests), of which 90 pass; three others that were on pass as well. `calc-zero-percent-height` of `css/css-values` fails now: it passed because there was no `CSS.registerProperty()`, which left the height at `auto`; `calc(0% + 0px)` is `0px` in the engine.

## Not done

- `attr()` in a value with a type: it stays as it is, and no property takes it.
- Typed OM (`computedStyleMap()`, 3 tests), `ident()`, `sibling-index()`.
- `color(srgb …)` as the computed value of `color-mix()` and relative colours: no property of the engine has it.
- `sign()` in an angle, a time or a resolution, and products of units (`calc(5px * 3px / 6px)`).
- A `url()` of a property that is not registered is absolute by its sheet; it should be by the document when it is used.
- `mix()` between transforms that need the size of a box.
- `inherit` for `transition-property` and `transition-duration` alone.
- Transitions that go on when the `@property` rule is removed.
- The size of an `<iframe>` a script just set, for `vw` in an initial value: the frame gets it with the next frame.
