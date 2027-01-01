//! E218-M1: `line-clamp` and its longhands: `max-lines`, `block-ellipsis` and `continue`
//! (CSS Overflow 4 §4).

use starfish_css::{parse_component_values, Component};

/// What `continue` does with the content that does not fit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Continue {
    Normal,
    Collapse,
    // shortcut: a box clamps with it as with `collapse`, and a multi-column one not at all;
    // upgrade when a page cuts its columns off.
    Discard,
    /// What `-webkit-line-clamp` sets: for a vertical `-webkit-box` only.
    Legacy,
}

/// What ends the last line before the clamp point.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BlockEllipsis {
    None,
    Auto,
    Text(Box<str>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineClamp {
    /// `max-lines`: how many, and whether the height of the box counts too.
    pub lines: Option<u32>,
    pub by_height: bool,
    pub ellipsis: BlockEllipsis,
    pub how: Continue,
}

impl LineClamp {
    pub(crate) const INITIAL: LineClamp =
        LineClamp { lines: None, by_height: true, ellipsis: BlockEllipsis::None, how: Continue::Normal };

    /// The text at the end of the last line.
    pub fn ending(&self) -> &str {
        match &self.ellipsis {
            BlockEllipsis::None => "",
            BlockEllipsis::Auto => "\u{2026}",
            BlockEllipsis::Text(t) => t,
        }
    }

    /// The value of a longhand, as `specified` writes it.
    pub(crate) fn get(&self, name: &str) -> String {
        match name {
            "max-lines" => match (self.lines, self.by_height) {
                (None, _) => "auto".into(),
                (Some(n), true) => format!("{n} auto"),
                (Some(n), false) => n.to_string(),
            },
            "block-ellipsis" => match &self.ellipsis {
                BlockEllipsis::None => "no-ellipsis".into(),
                BlockEllipsis::Auto => "ellipsis".into(),
                BlockEllipsis::Text(t) => quoted(t),
            },
            _ => match self.how {
                Continue::Normal => "normal",
                Continue::Collapse => "collapse",
                Continue::Discard => "discard",
                Continue::Legacy => "-webkit-legacy",
            }
            .into(),
        }
    }

    /// Set a longhand, or all of them by a shorthand, to what `comps` says, if it is valid.
    pub(crate) fn set(&mut self, name: &str, comps: &[Component]) {
        let Some(v) = parse(name, comps) else { return };
        match name {
            "max-lines" => (self.lines, self.by_height) = (v.lines, v.by_height),
            "block-ellipsis" => self.ellipsis = v.ellipsis,
            "continue" => self.how = v.how,
            _ => *self = v,
        }
    }
}

fn quoted(t: &str) -> String {
    format!("\"{}\"", t.replace('\\', "\\\\").replace('"', "\\\""))
}

/// The value `comps` of `name`, a longhand or a shorthand; what it does not set is initial.
fn parse(name: &str, comps: &[Component]) -> Option<LineClamp> {
    let (mut lines, mut auto, mut ellipsis, mut how) = (None, false, None, None);
    let (max, end, go) = match name {
        "max-lines" => (true, false, false),
        "block-ellipsis" => (false, true, false),
        "continue" => (false, false, true),
        _ => (true, true, true),
    };
    let short = max && end;
    for c in comps {
        let twice = match c {
            Component::Number(n) if max && *n >= 1.0 && n.fract() == 0.0 => lines.replace(*n as u32).is_some(),
            Component::Str(s) if end => ellipsis.replace(BlockEllipsis::Text(s.as_str().into())).is_some(),
            Component::Keyword(k) => match &*k.to_ascii_lowercase() {
                "none" if short && comps.len() == 1 => return Some(LineClamp::INITIAL),
                "auto" if max => std::mem::replace(&mut auto, true),
                "ellipsis" if end => ellipsis.replace(BlockEllipsis::Auto).is_some(),
                "no-ellipsis" if end => ellipsis.replace(BlockEllipsis::None).is_some(),
                "-webkit-legacy" if go => how.replace(Continue::Legacy).is_some(),
                "normal" if go && !short => how.replace(Continue::Normal).is_some(),
                "collapse" if go && !short => how.replace(Continue::Collapse).is_some(),
                "discard" if go && !short => how.replace(Continue::Discard).is_some(),
                _ => return None,
            },
            _ => return None,
        };
        if twice {
            return None;
        }
    }
    let plain = lines.is_some() && !auto && ellipsis.is_none() && how.is_none();
    let any = lines.is_some() || auto || ellipsis.is_some();
    match name {
        "-webkit-line-clamp" if !plain => return None,
        "-webkit-line-clamp" => how = Some(Continue::Legacy),
        "line-clamp" if !any => return None,
        "continue" if how.is_none() => return None,
        "max-lines" | "block-ellipsis" if !any => return None,
        _ => {}
    }
    Some(LineClamp {
        lines,
        by_height: auto || lines.is_none(),
        ellipsis: ellipsis.unwrap_or(BlockEllipsis::Auto),
        how: how.unwrap_or(Continue::Collapse),
    })
}

/// The values of the longhands when the shorthand `name` is `value`.
pub(crate) fn expand(name: &str, value: &str) -> Option<Vec<String>> {
    let v = parse(name, &parse_component_values(value))?;
    Some(LONGHANDS.iter().map(|n| v.get(n)).collect())
}

pub(crate) const LONGHANDS: [&str; 3] = ["max-lines", "block-ellipsis", "continue"];

/// The shorthand `name` of what `get` says its longhands are; empty: there is none.
pub(crate) fn shorthand(name: &str, get: &dyn Fn(&str) -> String) -> String {
    let [lines, ellipsis, how] = LONGHANDS.map(get);
    let legacy = how == "-webkit-legacy";
    let none = lines == "auto" && ellipsis == "no-ellipsis";
    match (name, &*how) {
        (_, "normal") if none => "none".into(),
        (_, "normal" | "discard") => String::new(),
        ("-webkit-line-clamp", _) => match legacy && ellipsis == "ellipsis" && lines.parse::<u32>().is_ok() {
            true => lines,
            false => String::new(),
        },
        _ => {
            let parts = [
                Some(lines.as_str()).filter(|l| *l != "auto" || ellipsis == "ellipsis"),
                Some(ellipsis.as_str()).filter(|e| *e != "ellipsis"),
                legacy.then_some("-webkit-legacy"),
            ];
            parts.into_iter().flatten().collect::<Vec<_>>().join(" ")
        }
    }
}

/// `value` of `name` as CSSOM writes it. `None`: not a property of here; `Some(None)`: not a
/// value of it.
pub(crate) fn specified(name: &str, value: &str) -> Option<Option<String>> {
    if LONGHANDS.contains(&name) {
        return Some(parse(name, &parse_component_values(value)).map(|v| v.get(name)));
    }
    matches!(name, "line-clamp" | "-webkit-line-clamp").then(|| {
        let v = parse(name, &parse_component_values(value))?;
        Some(shorthand(name, &|n| v.get(n)))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_are_written_back() {
        for (name, value, want) in [
            ("line-clamp", "none", Some("none")),
            ("line-clamp", "ellipsis", Some("auto")),
            ("line-clamp", "auto 11", Some("11 auto")),
            ("line-clamp", "ellipsis 11", Some("11")),
            ("line-clamp", "\" etc. \" 12", Some("12 \" etc. \"")),
            ("line-clamp", "no-ellipsis -webkit-legacy", Some("no-ellipsis -webkit-legacy")),
            ("line-clamp", "3 auto -webkit-legacy", Some("3 auto -webkit-legacy")),
            ("line-clamp", "-webkit-legacy", None),
            ("line-clamp", "3 none", None),
            ("line-clamp", "0", None),
            ("-webkit-line-clamp", "3", Some("3")),
            ("-webkit-line-clamp", "auto", None),
            ("max-lines", "auto 8", Some("8 auto")),
            ("max-lines", "3 4", None),
            ("block-ellipsis", "no-ellipsis", Some("no-ellipsis")),
            ("continue", "collapse", Some("collapse")),
            ("continue", "normal discard", None),
        ] {
            assert_eq!(specified(name, value).unwrap().as_deref(), want, "{name}: {value}");
        }
    }
}
