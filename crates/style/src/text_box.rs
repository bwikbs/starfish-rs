//! E219-M1: `text-box` and its longhands, `text-box-trim` and `text-box-edge` (CSS Inline 3 §5).

use starfish_css::{parse_component_values, Component};

/// A metric of the font. Over the text it can be all but `Alphabetic`, under it all but `Cap`
/// and `Ex`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextEdge {
    Text,
    // shortcut: both are as `Text`; upgrade when fonts give the sides of their ideographs.
    Ideographic,
    IdeographicInk,
    Cap,
    Ex,
    Alphabetic,
}

/// `text-box-trim`: whether the first and the last line are trimmed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TextBoxTrim {
    pub start: bool,
    pub end: bool,
}

/// `text-box-edge`: the metrics over and under the text; `None`: `auto`.
pub type TextBoxEdge = Option<(TextEdge, TextEdge)>;

pub(crate) const LONGHANDS: [&str; 2] = ["text-box-trim", "text-box-edge"];

fn trim(k: &str) -> Option<TextBoxTrim> {
    let (start, end) = match k {
        "none" => (false, false),
        "trim-start" => (true, false),
        "trim-end" => (false, true),
        "trim-both" => (true, true),
        _ => return None,
    };
    Some(TextBoxTrim { start, end })
}

fn edge(k: &[&str]) -> Option<TextBoxEdge> {
    use TextEdge::*;
    let of = |k: &str| {
        Some(match k {
            "text" => Text,
            "ideographic" => Ideographic,
            "ideographic-ink" => IdeographicInk,
            "cap" => Cap,
            "ex" => Ex,
            "alphabetic" => Alphabetic,
            _ => return None,
        })
    };
    match k {
        ["auto"] => Some(None),
        [one] => Some(Some(match of(one)? {
            e @ (Cap | Ex) => (e, Text),
            Alphabetic => (Text, Alphabetic),
            e => (e, e),
        })),
        [over, under] => match (of(over)?, of(under)?) {
            (Alphabetic, _) | (_, Cap | Ex) => None,
            both => Some(Some(both)),
        },
        _ => None,
    }
}

/// The value `comps` of `name`, a longhand or the shorthand; what it does not set is initial.
pub(crate) fn parse(name: &str, comps: &[Component]) -> Option<(TextBoxTrim, TextBoxEdge)> {
    let word = |c: &Component| match c {
        Component::Keyword(k) => Some(k.to_ascii_lowercase()),
        _ => None,
    };
    let words: Vec<String> = comps.iter().map(word).collect::<Option<_>>()?;
    let mut words: Vec<&str> = words.iter().map(String::as_str).collect();
    let none = TextBoxTrim::default();
    match (name, &words[..]) {
        ("text-box-trim", [one]) => return Some((trim(one)?, None)),
        ("text-box-edge", _) => return Some((none, edge(&words)?)),
        ("text-box", ["normal"]) => return Some((none, None)),
        ("text-box", [_, ..]) => {}
        _ => return None,
    }
    // `text-box-trim` is before or after the other.
    let (first, last) = (trim(words[0]), trim(words[words.len() - 1]));
    match (first, last) {
        (Some(_), _) => drop(words.remove(0)),
        (_, Some(_)) => drop(words.pop()),
        _ => {}
    }
    let edge = if words.is_empty() { None } else { edge(&words)? };
    Some((first.or(last).unwrap_or(TextBoxTrim { start: true, end: true }), edge))
}

/// The value of a longhand, or of the shorthand, as CSSOM writes it.
pub(crate) fn text(name: &str, (trim, edge): (TextBoxTrim, TextBoxEdge)) -> String {
    use TextEdge::*;
    let trims = match (trim.start, trim.end) {
        (false, false) => "none",
        (true, false) => "trim-start",
        (false, true) => "trim-end",
        (true, true) => "trim-both",
    };
    let of = |e| match e {
        Text => "text",
        Ideographic => "ideographic",
        IdeographicInk => "ideographic-ink",
        Cap => "cap",
        Ex => "ex",
        Alphabetic => "alphabetic",
    };
    let edges = match edge {
        None => "auto".into(),
        Some((e @ (Cap | Ex), Text)) | Some((Text, e @ Alphabetic)) => of(e).to_string(),
        Some((a, b)) if a == b => of(a).into(),
        Some((a, b)) => format!("{} {}", of(a), of(b)),
    };
    match (name, edge, trims) {
        ("text-box-trim", ..) => trims.into(),
        ("text-box-edge", ..) | (_, Some(_), "trim-both") => edges,
        (_, None, "none") => "normal".into(),
        (_, None, _) => trims.into(),
        (_, Some(_), _) => format!("{trims} {edges}"),
    }
}

/// The values of the longhands when the shorthand is `value`.
pub(crate) fn expand(value: &str) -> Option<Vec<String>> {
    let v = parse("text-box", &parse_component_values(value))?;
    Some(LONGHANDS.iter().map(|n| text(n, v)).collect())
}

/// The shorthand of what `get` says its longhands are; empty: there is none.
pub(crate) fn shorthand(get: &dyn Fn(&str) -> String) -> String {
    let [trim, edge] = LONGHANDS.map(|n| parse(n, &parse_component_values(&get(n))));
    trim.zip(edge).map_or(String::new(), |(t, e)| text("text-box", (t.0, e.1)))
}

/// `value` of `name` as CSSOM writes it. `None`: not a property of here; `Some(None)`: not a
/// value of it.
pub(crate) fn specified(name: &str, value: &str) -> Option<Option<String>> {
    let here = name == "text-box" || LONGHANDS.contains(&name);
    here.then(|| Some(text(name, parse(name, &parse_component_values(value))?)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_are_written_back() {
        for (name, value, want) in [
            ("text-box", "auto none", Some("normal")),
            ("text-box", "auto", Some("trim-both")),
            ("text-box", "text alphabetic", Some("alphabetic")),
            ("text-box", "ex text trim-end", Some("trim-end ex")),
            ("text-box", "cap none alphabetic", None),
            ("text-box", "none none", None),
            ("text-box-edge", "text ideographic", Some("text ideographic")),
            ("text-box-edge", "text ex", None),
            ("text-box-trim", "trim-start trim-end", None),
        ] {
            assert_eq!(specified(name, value).unwrap().as_deref(), want, "{name}: {value}");
        }
    }
}
