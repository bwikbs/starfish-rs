# Roadmap — Epic 164: only what has another answer

After Epic 163 the slow pages restyled in part, but the part was most of the page: cnn.com cascaded 350,000
elements for 360 changes, cloudflare.com 400,000 for 1,400.

## Milestones

| Milestone | What | Where | ✅ |
|---|---|---|---|
| **E164-M1** | Children are left alone when what changed in their parent is nothing they take from it (`opacity`, `width`…). | `style/src/lib.rs`, `computed.rs`, `cascade.rs` | ✅ |
| **E164-M2** | The answers of `:has(+ …)` and `:has(~ …)` are kept, too. After a full cascade the answers for the elements with much in them are worked out at once. Attributes with a `-` in their name count only where a selector names them. | `style/src/restyle_mutation.rs`, `js/src/dom/shown.rs` | ✅ |
| **E164-M3** | `:empty` counts when an element becomes empty or stops being so, `:nth-child(… of S)` for the elements it can match. An element with white space in it is not `:empty`, as in browsers. | `style/src/restyle_mutation.rs`, `dom/src/lib.rs` | ✅ |

## How it works

- **What a child takes.** `ComputedStyle::passes_on_as` compares all that `cascade` reads of a parent: `inherit_from()`, the
  custom properties and whether it is a flex or grid container. A style with a declaration of `inherit` has
  `takes_parent`, and is cascaded again whatever changed.
- **Nowhere in the page.** A `:has()` of descendants only that says no of the root element says no of every other one.
  So the first change after a full cascade does not take an unknown answer for another one.
- `tests/e103_restyle_mutation.rs` compares partial and full styles after random changes, with these rules as well.

## Numbers

Processor time in seconds, two loads each with the build of Epic 163 and this one, by turns:

| Page | Before | Now |
|---|---|---|
| github.com | 38, 41 | 14, 16 |
| cloudflare.com | 32, 32 | 13, 13 |
| cnn.com | 51, 53 | 40, 42 |
| stripe.com | 13, 13 | 10, 11 |
| notion.com | 9.4, 9.1 | 8.1, 8.1 |
| tailwindcss.com, daum.net | 6.5, 20 | the same |

bbc.com is about the same (36 to 41 s with either build), but 2 of 14 loads with this one took over 110 s; none of the 8
with the one before. One of the two was sampled: 76 of 110 s were one script computing, with no style code
in it. Which script that is, and why only at times, is not known.

WPT, all 340 lists: as before, nothing lost.

## Not done

- A changed list of sheets styles the page in full; so does `:hover` in a `:has()`.
- A class that `S` in `:nth-child(… of S)` names restyles all siblings.
- cnn.com takes over 50 s: scripts (its own and those of its frames) and the network.
