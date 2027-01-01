//! E220-M1: `margin-trim` (CSS Box 4 §4.3).

use starfish_css::{parse_component_values, Component};

/// Which margins of its children a box takes off where they are at its edges.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct MarginTrim {
    pub block_start: bool,
    pub inline_start: bool,
    pub block_end: bool,
    pub inline_end: bool,
}

/// The sides in the order they are written in.
const SIDES: [&str; 4] = ["block-start", "inline-start", "block-end", "inline-end"];

/// The sides that `comps` names, in the order written; `None`: no value.
fn sides(comps: &[Component]) -> Option<Vec<usize>> {
    let mut out: Vec<usize> = Vec::new();
    let mut whole = None;
    for c in comps {
        let Component::Keyword(k) = c else { return None };
        let k = k.to_ascii_lowercase();
        let of = match &*k {
            "none" if comps.len() == 1 => return Some(out),
            "block" => vec![0, 2],
            "inline" => vec![1, 3],
            _ => vec![SIDES.iter().position(|s| *s == k)?],
        };
        // (Not `block` with a single side.)
        if *whole.get_or_insert(of.len()) != of.len() || of.iter().any(|i| out.contains(i)) {
            return None;
        }
        out.extend(of);
    }
    (!out.is_empty()).then_some(out)
}

fn text(sides: &[usize]) -> String {
    let has = |i| sides.contains(&i);
    match (has(0) && has(2), has(1) && has(3), sides.len()) {
        (_, _, 0) => "none".into(),
        (true, _, 2) => "block".into(),
        (_, true, 2) => "inline".into(),
        (_, _, 4) => "block inline".into(),
        _ => sides.iter().map(|&i| SIDES[i]).collect::<Vec<_>>().join(" "),
    }
}

impl MarginTrim {
    pub(crate) fn parse(comps: &[Component]) -> Option<MarginTrim> {
        let of = sides(comps)?;
        let [block_start, inline_start, block_end, inline_end] = [0, 1, 2, 3].map(|i| of.contains(&i));
        Some(MarginTrim { block_start, inline_start, block_end, inline_end })
    }

    /// The computed value.
    pub(crate) fn text(self) -> String {
        let on = [self.block_start, self.inline_start, self.block_end, self.inline_end];
        text(&(0..4).filter(|&i| on[i]).collect::<Vec<_>>())
    }
}

/// `value` as CSSOM writes it, if it is one.
pub(crate) fn specified(value: &str) -> Option<String> {
    let comps = parse_component_values(value);
    let of = sides(&comps)?;
    // (Only the two words keep their order.)
    Some(if comps.len() == 2 && of == [1, 3, 0, 2] { "inline block".into() } else { text(&of) })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_are_written_back() {
        for (value, want) in [
            ("block-end block-start", Some("block")),
            ("inline block", Some("inline block")),
            ("inline-start block-end block-start inline-end", Some("block inline")),
            ("inline-start inline-end block-start block-end", Some("block inline")),
            ("inline-start block-start", Some("inline-start block-start")),
            ("block inline-start", None),
            ("none block", None),
            ("", None),
        ] {
            assert_eq!(specified(value).as_deref(), want, "{value}");
        }
    }
}
