//! E171-M2: the text of style sheets, as `sheets.js` reads it into rules.

/// `\s` of JavaScript.
fn space(c: char) -> bool {
    c == '\u{feff}' || (c.is_whitespace() && c != '\u{85}')
}

/// `text` without comments and with one space for each run of them, but in strings.
pub(super) fn strip(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let (mut rest, mut gap) = (text, false);
    while let Some(c) = rest.chars().next() {
        if let Some(comment) = rest.strip_prefix("/*") {
            rest = comment.find("*/").map_or("", |end| &comment[end + 2..]);
            continue;
        }
        let mut len = c.len_utf8();
        if space(c) {
            gap = !out.is_empty();
        } else {
            if std::mem::take(&mut gap) {
                out.push(' ');
            }
            if matches!(c, '"' | '\'') {
                let end = rest[1..].char_indices().scan(false, |escaped, (i, n)| {
                    let open = *escaped || n != c && n != '\n';
                    *escaped = n == '\\' && !*escaped;
                    open.then_some(i + n.len_utf8())
                });
                len = (1 + end.last().unwrap_or(0) + 1).min(rest.len());
            }
            out.push_str(&rest[..len]);
        }
        rest = &rest[len..];
    }
    out
}

/// The top-level rules of `css`: the prelude, and the body (`None` for a statement).
pub(super) fn rules(css: &str) -> Vec<(String, Option<&str>)> {
    let bytes = css.as_bytes();
    // (What is looked for is ASCII, so a slice never cuts a character.)
    let slice = |from: usize, to: usize| css.get(from..to.min(css.len())).unwrap_or("");
    let mut out = Vec::new();
    let (mut start, mut depth, mut open, mut prelude) = (0, 0, 0, "");
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'/' if bytes.get(i + 1) == Some(&b'*') => {
                i = css[i + 2..].find("*/").map_or(bytes.len(), |end| i + 2 + end + 1);
            }
            quote @ (b'"' | b'\'') => {
                i += 1;
                while i < bytes.len() && bytes[i] != quote && bytes[i] != b'\n' {
                    i += if bytes[i] == b'\\' { 2 } else { 1 };
                }
            }
            b'\\' => i += 1,
            b'{' => {
                if depth == 0 {
                    (prelude, open) = (slice(start, i), i + 1);
                }
                depth += 1;
            }
            b'}' if depth == 0 => start = i + 1,
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    // E225-M1: a condition that is not known is shown as it was written.
                    let whole = prelude.trim().starts_with("@container") && !prelude.contains("/*");
                    let prelude = if whole { prelude.trim().to_string() } else { strip(prelude) };
                    out.push((prelude, Some(slice(open, i))));
                    start = i + 1;
                }
            }
            b';' if depth == 0 => {
                let text = strip(slice(start, i));
                if !text.is_empty() {
                    out.push((text, None));
                }
                start = i + 1;
            }
            _ => {}
        }
        i += 1;
    }
    if depth > 0 {
        out.push((strip(prelude), Some(slice(open, css.len()))));
    } else {
        let text = strip(slice(start, css.len()));
        if text.starts_with('@') {
            out.push((text, None));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sheets_are_read_into_rules() {
        let css = "@import 'a;b'; /* { */ a>b,c~d /*x*/ { x: '}'; } } é\\{f{}\n@media  (a) { p { } q { } } ; @layer z";
        let got: Vec<_> = rules(css);
        let want = [
            ("@import 'a;b'", None),
            ("a>b,c~d", Some(" x: '}'; ")),
            ("é\\{f", Some("")),
            ("@media (a)", Some(" p { } q { } ")),
            ("@layer z", None),
        ];
        assert_eq!(got, want.map(|(p, b)| (p.to_string(), b)));
        assert_eq!(rules("a { b: '\\"), [("a".to_string(), Some(" b: '\\"))]);
        assert_eq!(rules("a { /* x"), [("a".to_string(), Some(" /* x"))]);
        assert_eq!(strip("a  'b  /*\\'  c'  \"d"), "a 'b  /*\\'  c' \"d");
        assert_eq!(strip("\u{feff} a/**/b /* */ c\t\n/* d"), "ab c");
    }
}
