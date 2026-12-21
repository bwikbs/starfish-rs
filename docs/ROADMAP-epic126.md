# Roadmap — Epic 126: CSS tokenizer — non-ASCII names, url tokens, blocks

Runs after Epic 125. The CSS tokenizer pushed every byte of a non-ASCII
name as a char of its own: `.tést` became `.tÃ©st`, so no selector, font
family, counter or animation name with a non-ASCII letter matched (a branch
that read whole UTF-8 chars was there, but never reached). An unquoted
`url(` was a plain function: a `/*` in it began a comment and a bad url
(`url( { x )`) did not drop its declaration. A `}` inside `[ ( ] ) ]` ended
the rule. And `document.styleSheets` read a `<link>` sheet's text as UTF-8
whatever its charset. `css/CSS2/syntax/` passed 22 of the 48 encoding,
`@charset`, url and block tests in it at `22bb6cd2c`.

## Where it stands

Measured at `22bb6cd2c` (after Epic 125):

| Group | Fail | What is wrong |
|---|---|---|
| `at-charset-*`, `character-encoding-03*` | 21 | non-ASCII class names (`.平和`, `.tést`) never match: the decoding was right |
| `uri-012`, `uri-016` | 2 | `/*` in an unquoted url is a comment; a bad url keeps its declaration |
| `blocks-001` | 1 | a `}` in a `[ … ]` block ends the rule |
| `escapes-001`, `declarations-009` | 2 | default font is sans, not serif; nested `@media` in a style rule |

## Design

- **M1** (`css/src/tokenizer.rs`): a name takes whole UTF-8 chars. The
  CSSOM text of a `<link>` sheet is decoded as the style pass decodes it
  (BOM, HTTP `charset`, `@charset`, `<link charset>`, the page's encoding).
- **M2**: an unquoted `url(` is a url token (CSS Syntax §4.3.6): its text
  runs to `)`, comments and braces included, and the parser keeps slicing
  it as a `url` function (a `UrlBody` token between `Function` and `)`). A
  bad url (a quote, `(`, a space before more text) is a `BadUrl` token and
  drops its declaration. The `*{…}` wraps that parse a style attribute or a
  value close the block at the end, so an unclosed `url(` does not take the
  wrap's `}` in.
- **M3** (`css/src/parser.rs`): a component value ends at its own closer: a
  `}` in `[ ( ] ) ]` is a token of the block.

## Milestones

| # | What | Files | Check | Status |
|---|---|---|---|---|
| **E126-M1** | Plan; non-ASCII names; CSSOM text of a link sheet decoded. | `css/src/tokenizer.rs`, `js/src/dom/sheets.rs` | `CSS2/syntax/` | ✅ |
| **E126-M2** | url tokens, bad urls; wraps closed at the end. | `tokenizer.rs`, `parser.rs`, `js/src/dom/style.rs`, `style/src/{cascade,properties,lib}.rs` | `uri-012`, `uri-016` | ✅ |
| **E126-M3** | Matched closers in a component value. | `parser.rs` | `blocks-001` | ✅ |
| **E126-M4** | Integration: every list against `tests/wpt/baseline/`; example; bench; HANDOFF. | docs | no loss | |
