# Roadmap — Epic 163: a change styles what it changes

With the network out of the way (Epic 162), the slowest pages spent their time on styles: notion.com and cnn.com
styled the whole page again for most changes of a script. The search for the reasons also found `:has()`
answering wrongly.

## Milestones

| Milestone | What | Where | ✅ |
|---|---|---|---|
| **E163-M1** | A `:has()` in another, or with an invalid selector in it, is invalid, as in Chrome: the rule goes; in `:is()` and `:where()` only the item. | `css/src/parser.rs` | ✅ |
| **E163-M2** | Pages with `@scope` restyle in part. | `style/src/lib.rs`, `restyle_mutation.rs`, `animate.rs` | ✅ |
| **E163-M3** | What the selectors of the sheets read (`Reach`) is worked out once for a set of sheets, not at each change. | `style/src/restyle_mutation.rs` | ✅ |
| **E163-M4** | `:has(> .a .b)`, `:has(+ .a .b)` and the like begin at their element. `&` is the parent selector as a whole, not its text. `:nth-child(… of S)` in a `:has()` restyles in part. | `style/src/matching.rs`, `css/src/parser.rs` | ✅ |
| **E163-M5** | A style change event compares two sets of custom properties once, not for each element. | `style/src/animate.rs` | ✅ |
| **E163-M6** | The answers of a `:has()` left of a combinator are kept: with the same answer, what is below is left alone. | `style/src/restyle_mutation.rs` | ✅ |

## How it works

- **`:has()` forwards.** `has_from` goes from the element along the combinators. Before, each candidate was matched
  right to left on its own, so `.a` in `:has(.a .b)` could be outside of the element, and `:has(> .a .b)` never matched.
- **Answers.** `html:has(.x) .y` made each change that may touch `.x` style the page again. `StyledTree::has_answers`
  has what each such `:has()` (`Reach::asks`, equal ones once) said of an element. It counts only for a `:has()` that
  reads what is in its element: not for `+`, `~`, `:lang()`, `:disabled` or a complex selector in its `:is()`.
- `tests/e103_restyle_mutation.rs` compares partial and full styles after random changes; it has scopes, places
  and kept answers now.

## Numbers

Processor time in seconds, two loads each with the build before and this one, by turns:

| Page | Before | Now |
|---|---|---|
| notion.com | 49, 47 | 9, 9 |
| cnn.com | 78, 76 | 50, 51 |
| stripe.com | 18, 19 | 13, 13 |
| cloudflare.com | 37, 35 | 32, 34 |
| tailwindcss.com | 7.5, 7.3 | 6.6, 6.6 |
| daum.net | 20, 21 | 19, 19 |
| github.com | 41, 41 | 38, 41 |
| bbc.com | 41, 42 | 25, 47 |

WPT, all 340 lists: as before, nothing lost.

## Not done

- `:hover` or `:focus` in a `:has()`, or in the root or limit of a scope: a change of it styles the page in full.
- A changed list of sheets styles the page in full.
- A nested rule reads back as the rules it stands for (`cssText`), and `:is(:has(:has(a)), b)` with the dropped item.
- `getComputedStyle().top` of a `position: relative` element is `auto`, not the used `0px`.
