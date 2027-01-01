//! E227-M1: `anchor()` and `anchor-size()` (CSS Anchor Positioning 1 §3.2, §5.1).

use crate::{math_types, serialize_specified_math, split_ws_top};

thread_local!(pub(crate) static SEEN: std::cell::Cell<bool> = const { std::cell::Cell::new(false) });

/// Whether a declaration of these properties was parsed yet, for a page of this thread.
pub fn anchors_seen() -> bool {
    SEEN.get()
}

/// One of the two functions.
#[derive(Clone, Debug, PartialEq)]
pub struct AnchorFn {
    /// `anchor-size()`.
    pub size: bool,
    /// The `--name` of the anchor; `None`: the default one.
    pub name: Option<String>,
    /// The side, a percentage or a math function of them, or the dimension; empty when the
    /// property tells.
    pub what: String,
    /// What it is without such an anchor.
    pub or: Option<String>,
}

const SIDES: [&str; 11] =
    ["inside", "outside", "top", "left", "right", "bottom", "start", "end", "self-start", "self-end", "center"];
const DIMENSIONS: [&str; 6] = ["width", "height", "block", "inline", "self-block", "self-inline"];

/// The first `,` of `s` in no bracket.
fn comma(s: &str) -> Option<usize> {
    let mut depth = 0;
    s.char_indices().find_map(|(i, c)| {
        match c {
            '(' => depth += 1,
            ')' => depth -= 1,
            ',' if depth == 0 => return Some(i),
            _ => {}
        }
        None
    })
}

/// `text` as a `<length-percentage>` with these functions in it, as it is serialized.
fn length(text: &str) -> Option<String> {
    let [t] = split_ws_top(text)[..] else { return None };
    if has_anchor(t) && spans(t).first() == Some(&(0, t.len())) {
        return AnchorFn::parse(t).map(|f| f.to_string());
    }
    let t = serialize_specified_math(t)?;
    if t.ends_with(')') {
        let mut lower = t.to_ascii_lowercase();
        lower.truncate(lower.find('(')?);
        let known = ["calc", "min", "max", "clamp"].contains(&&*lower);
        let kinds = math_types(&t)?;
        return (!known || kinds.iter().all(|k| matches!(k.0, "length" | "percent"))).then_some(t);
    }
    // (A dimension has the type of a `calc()` of it.)
    match math_types(&format!("calc({t})"))?[..] {
        [("length" | "percent", _)] => Some(t),
        [("number", _)] if t.parse() == Ok(0.0) => Some("0px".into()),
        _ => None,
    }
}

impl AnchorFn {
    /// That `text` is, as a whole.
    pub fn parse(text: &str) -> Option<AnchorFn> {
        let (name, rest) = text.trim().split_once('(')?;
        let size = match () {
            _ if name.eq_ignore_ascii_case("anchor") => false,
            _ if name.eq_ignore_ascii_case("anchor-size") => true,
            _ => return None,
        };
        AnchorFn::of(size, rest.strip_suffix(')')?)
    }

    pub fn of(size: bool, args: &str) -> Option<AnchorFn> {
        // (Without a name and a dimension the comma goes too.)
        if let Some(or) = Some(args).filter(|a| size && comma(a).is_none()).and_then(length) {
            return Some(AnchorFn { size, name: None, what: String::new(), or: Some(or) });
        }
        let (head, or) = match comma(args) {
            Some(i) => (&args[..i], Some(length(&args[i + 1..])?)),
            None => (args, None),
        };
        let (mut name, mut what) = (None, String::new());
        for word in split_ws_top(head) {
            let lower = word.to_ascii_lowercase();
            if word.starts_with("--") && word.len() > 2 && name.is_none() {
                name = Some(word.to_string());
            } else if !what.is_empty() {
                return None;
            } else if (if size { &DIMENSIONS[..] } else { &SIDES[..] }).contains(&&*lower) {
                what = lower;
            } else if !size {
                let text = serialize_specified_math(&lower)?;
                let math = if text.ends_with(')') { text.clone() } else { format!("calc({text})") };
                match math_types(&math)?[..] {
                    [("percent", _)] => what = text,
                    _ => return None,
                }
            } else {
                return None;
            }
        }
        // (`anchor-size(, 1px)` has a comma too many.)
        let none = name.is_none() && what.is_empty();
        (!(none && or.is_some() && comma(args).is_some()) && (size || !what.is_empty())).then_some(AnchorFn { size, name, what, or })
    }
}

impl std::fmt::Display for AnchorFn {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let what = Some(self.what.as_str()).filter(|w| !w.is_empty());
        let head: Vec<_> = self.name.as_deref().into_iter().chain(what).collect();
        write!(f, "{}({}", if self.size { "anchor-size" } else { "anchor" }, head.join(" "))?;
        match &self.or {
            Some(or) if head.is_empty() => write!(f, "{or})"),
            Some(or) => write!(f, ", {or})"),
            None => write!(f, ")"),
        }
    }
}

/// Each of the functions in `value` that is in no other one: where it is.
fn spans(value: &str) -> Vec<(usize, usize)> {
    let lower = value.to_ascii_lowercase();
    let (mut out, mut from) = (Vec::new(), 0);
    while let Some(i) = lower[from..].find("anchor").map(|i| i + from) {
        let end = i + if lower[i..].starts_with("anchor-size(") { 11 } else { 6 };
        let inside = lower[..i].ends_with(|c: char| c.is_alphanumeric() || c == '-' || c == '_');
        from = end;
        if inside || !lower[end..].starts_with('(') {
            continue;
        }
        let mut depth = 0;
        let close = lower[end..].char_indices().find(|(_, c)| {
            depth += i32::from(*c == '(') - i32::from(*c == ')');
            depth == 0
        });
        let Some((n, _)) = close else { break };
        from = end + n + 1;
        out.push((i, from));
    }
    out
}

/// Whether there is an `anchor()` or an `anchor-size()` in `value`.
pub fn has_anchor(value: &str) -> bool {
    !spans(value).is_empty()
}

/// `value` with each of the functions as `of` has it. `None`: it has one that is not valid, or
/// for which there is nothing.
pub fn replace_anchors(value: &str, of: &mut dyn FnMut(&AnchorFn) -> Option<String>) -> Option<String> {
    let (mut out, mut from) = (String::new(), 0);
    for (start, end) in spans(value) {
        out += &value[from..start];
        out += &of(&AnchorFn::parse(&value[start..end])?)?;
        from = end;
    }
    Some(out + &value[from..])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn functions_are_read_and_written() {
        let text = |v: &str| AnchorFn::parse(v).map(|f| f.to_string());
        for v in ["anchor(--a top)", "anchor(50%)", "anchor(left, anchor(--b right, 1px))", "anchor-size()", "anchor-size(10px)", "anchor-size(--a self-block, 50%)"] {
            assert_eq!(text(v).as_deref(), Some(v));
        }
        assert_eq!(text("ANCHOR(Top --a, 0)").as_deref(), Some("anchor(--a top, 0px)"));
        for v in ["anchor()", "anchor(--a)", "anchor(a top)", "anchor(--a 1px)", "anchor(top,)", "anchor(top, 1)", "anchor(top, 1px 2px)", "anchor(top, auto)", "anchor-size(top)", "anchor(left top)", "anchor(10px)", "anchor(top, anchor(a top))"] {
            assert_eq!(text(v), None, "{v}");
        }
        let math = |v| serialize_specified_math(v);
        assert_eq!(math("calc((anchor(top) + anchor(--b top)) / 2)").as_deref(), Some("calc(0.5 * (anchor(top) + anchor(--b top)))"));
        assert_eq!(math("calc(anchor(top, 1px) + 10%)").as_deref(), Some("calc(10% + anchor(top, 1px))"));
        assert_eq!(math("calc(anchor(a top) + 1px)"), None);
        let five = replace_anchors("calc(1px + anchor(top, anchor(left))) anchor-size()", &mut |f| Some(f.what.len().to_string()));
        assert_eq!(five.as_deref(), Some("calc(1px + 3) 0"));
    }
}
