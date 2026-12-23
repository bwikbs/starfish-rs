//! E156-M6: how a specified value is written (CSSOM §6.7.2): a number has a digit
//! before its point and no zeros at its end, a comma and a `/` have their spaces, and a
//! `0` that is a length has its unit.

/// The functions whose bare `0` is a length, and those where it is an angle.
const LENGTHS: [&str; 16] = [
    "translate", "translatex", "translatey", "translatez", "translate3d", "perspective", "blur",
    "drop-shadow", "inset", "xywh", "rect", "circle", "ellipse", "polygon", "minmax", "fit-content",
];
const ANGLES: [&str; 7] = ["rotate", "rotatex", "rotatey", "rotatez", "skewx", "skewy", "hue-rotate"];

/// Whether a bare `0` in the value of `prop` is a length.
fn length_prop(prop: &str) -> bool {
    matches!(
        prop,
        "background" | "object-position" | "background-size" | "background-position" | "background-position-x"
            | "background-position-y" | "mask-size" | "mask-position" | "transform-origin"
            | "perspective-origin" | "perspective" | "translate" | "border-spacing" | "flex-basis"
            | "text-indent" | "vertical-align" | "font-size" | "column-width" | "shape-margin"
            | "grid-template-columns" | "grid-template-rows" | "grid-auto-columns" | "grid-auto-rows"
    ) || prop.starts_with("border-") && prop.ends_with("radius")
        || prop.starts_with("scroll-margin")
        || prop.starts_with("scroll-padding")
}

/// `value` of the property `prop` as CSSOM writes it. Strings, `url()`s and what is in
/// a math function stay as they are.
pub fn tidy_specified(prop: &str, value: &str) -> String {
    let word = |c: char| c.is_alphanumeric() || matches!(c, '-' | '_' | '\\' | '#' | '%') || !c.is_ascii();
    let mut out = String::new();
    // The functions around, by name.
    let mut open: Vec<String> = Vec::new();
    let mut rest = value.trim();
    while let Some(c) = rest.chars().next() {
        let len = match c {
            '"' | '\'' => string_end(rest, c),
            _ if number_len(rest) > 0 => number_len(rest),
            _ if word(c) => {
                let mut escaped = false;
                let end = |ch: char| {
                    let was = escaped;
                    escaped = ch == '\\' && !was;
                    !was && !word(ch)
                };
                rest.find(end).unwrap_or(rest.len())
            }
            _ => c.len_utf8(),
        };
        let (token, after) = rest.split_at(len);
        rest = after;
        match c {
            '"' | '\'' => out += token,
            '(' => {
                open.push(String::new());
                out.push(c);
                rest = rest.trim_start();
            }
            ')' => {
                open.pop();
                out.truncate(out.trim_end().len());
                out.push(c);
                if rest.starts_with(char::is_alphabetic) {
                    out.push(' ');
                }
            }
            ',' => {
                out.truncate(out.trim_end().len());
                out += ", ";
                rest = rest.trim_start();
            }
            '/' if open.is_empty() => {
                out.truncate(out.trim_end().len());
                out += " / ";
                rest = rest.trim_start();
            }
            _ if number_len(token) > 0 => {
                // (Its unit goes with it.)
                let bare = !rest.starts_with(word);
                let number = canonical(token);
                out += &number;
                if bare && number == "0" {
                    out += match open.last().map(String::as_str) {
                        None if length_prop(prop) => "px",
                        Some(f) if LENGTHS.contains(&f) => "px",
                        // (`repeat()` has a count first, which is not 0.)
                        Some("repeat") if length_prop(prop) => "px",
                        Some(f) if ANGLES.contains(&f) => "deg",
                        _ => "",
                    };
                }
            }
            _ if len > 0 && word(c) && rest.starts_with('(') => {
                let name = token.to_ascii_lowercase();
                if matches!(name.as_str(), "url" | "src" | "calc" | "min" | "max" | "clamp" | "path" | "selector") {
                    let end = matching(rest);
                    out += token;
                    out += &rest[..end];
                    rest = &rest[end..];
                } else {
                    out += token;
                    out.push('(');
                    rest = rest[1..].trim_start();
                    open.push(name);
                }
            }
            _ => out += token,
        }
    }
    // The other words for the last step, which is what it is without one.
    if out.contains("steps(") {
        out = out.replace(", end)", ")").replace(", jump-end)", ")");
    }
    out
}

/// How long the number `s` starts with is: 0 when it starts with none, or with one that
/// has an exponent, which is left as it is.
fn number_len(s: &str) -> usize {
    let b = s.as_bytes();
    let digits = |from: usize| b[from..].iter().take_while(|c| c.is_ascii_digit()).count();
    let sign = usize::from(matches!(b.first(), Some(b'+' | b'-')));
    let whole = digits(sign);
    let mut end = sign + whole;
    if b.get(end) == Some(&b'.') && digits(end + 1) > 0 {
        end += 1 + digits(end + 1);
    } else if whole == 0 {
        return 0;
    }
    let exponent = matches!(b.get(end), Some(b'e' | b'E'))
        && b.get(end + 1).is_some_and(|c| c.is_ascii_digit() || matches!(c, b'+' | b'-'));
    if exponent { 0 } else { end }
}

fn canonical(number: &str) -> String {
    let (sign, digits) = match number.strip_prefix('-') {
        Some(d) => ("-", d),
        None => ("", number.trim_start_matches('+')),
    };
    let (whole, part) = digits.split_once('.').unwrap_or((digits, ""));
    let part = part.trim_end_matches('0');
    let whole = if whole.is_empty() { "0" } else { whole };
    if part.is_empty() { format!("{sign}{whole}") } else { format!("{sign}{whole}.{part}") }
}

/// The end of the string `s` starts with.
fn string_end(s: &str, quote: char) -> usize {
    let mut escaped = false;
    for (i, c) in s.char_indices().skip(1) {
        match c {
            _ if escaped => escaped = false,
            '\\' => escaped = true,
            c if c == quote => return i + 1,
            _ => {}
        }
    }
    s.len()
}

/// The end of the parenthesis `s` starts with.
fn matching(s: &str) -> usize {
    let (mut depth, mut i) = (0, 0);
    while let Some(c) = s[i..].chars().next() {
        if matches!(c, '"' | '\'') {
            i += string_end(&s[i..], c);
            continue;
        }
        i += c.len_utf8();
        depth += i32::from(c == '(') - i32::from(c == ')');
        if depth == 0 {
            return i;
        }
    }
    s.len()
}

#[cfg(test)]
mod tests {
    use super::tidy_specified;

    #[test]
    fn values_as_cssom_writes_them() {
        for (prop, value, want) in [
            ("transform", "translate3d(0,0,0)scale(.5)", "translate3d(0px, 0px, 0px) scale(0.5)"),
            ("transform", "rotate( 0 ) scale(+1.50, 0)", "rotate(0deg) scale(1.5, 0)"),
            ("transition-timing-function", "cubic-bezier(.2,1,.1,1),steps(4,end)", "cubic-bezier(0.2, 1, 0.1, 1), steps(4)"),
            ("grid-template-columns", "[a1 b] repeat(2,minmax(0,1fr)) 0", "[a1 b] repeat(2, minmax(0px, 1fr)) 0px"),
            ("background", "url(a,.5.png) 0 0 #0a0", "url(a,.5.png) 0px 0px #0a0"),
            ("width", "calc(1px*.5 + 0)", "calc(1px*.5 + 0)"),
            ("content", "\".5,0\\\",.5\"", "\".5,0\\\",.5\""),
            ("font-family", "a,b1,\\.5", "a, b1, \\.5"),
            ("aspect-ratio", "16/9", "16 / 9"),
            ("line-height", "0", "0"),
            ("margin", "-.5em 1e3px -0.0px", "-0.5em 1e3px -0px"),
            ("clip-path", "polygon(0 0,1px 0,é 0", "polygon(0px 0px, 1px 0px, é 0px"),
        ] {
            assert_eq!(tidy_specified(prop, value), want);
        }
    }
}
