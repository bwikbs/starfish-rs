# Roadmap — Epic 217: rubies

`display: ruby` and its parts, in place of an inline block of rows (CSS Ruby 1).

| Milestone | What | Where | ✅ |
|---|---|---|---|
| **E217-M1** | The `display` values of a ruby and its parts, `block ruby` too: each base has a column with its annotations, in the line around it; what is left out is made up (bases for stray annotations, a ruby for stray parts). `<rb>`, `<rt>`, `<rtc>` and `<rp>` end the part before them, which the parser did not know. | `layout/src/ruby.rs`; `RubyPart` in `style/src/computed.rs`; `html/src/tree_builder.rs` | ✅ |
| **E217-M2** | A line breaks between two bases where it could between their texts, and the underline of a box around a ruby goes under its bases. | `break_opportunities` in `layout/src/inline.rs` | ✅ |
| **E217-M3** | `ruby-align`: the shorter of base and annotation is spread over the column, or put at its start or its middle. | `align` and `spread` in `layout/src/ruby.rs` | ✅ |
| **E217-M4** | `ruby-overhang`: an annotation goes over the spaces beside it, and with `auto` also over half a character of text. The content widths of a box count with it. | `overhang` in `layout/src/ruby.rs` | ✅ |

WPT: 29,481 of 31,090 → 29,549 of 31,153. 63 tests are switched on (54 reftests, nine testharness.js files, six of them a new list), five that failed pass, and none is lost.

## Not done

- A line does not break inside a base or inside an annotation (`break-within-bases/*`).
- `ruby-merge`, and `ruby-position: inter-character` and `alternate`: they are at the side of `over`.
- A tab beside a ruby counts as a whole tab, wherever its stop is.
- The bases of a segment go in the direction of the line, not that of their container (`ruby-bidi-002`).
- `inline flow list-item` and the other long forms of `display` that hold more than a ruby.
- The rules for Chinese and Japanese that Firefox has in its own style sheet (`ruby-lang-specific-style-001`).
- `text-box-trim` and `text-autospace` at the edges of a ruby, and a clamped line after one.
