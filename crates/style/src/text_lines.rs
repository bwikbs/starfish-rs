//! E216-M2: the values of the properties of decoration lines and emphasis marks that take
//! several words (CSS Text Decoration 4 §2, §3).

use starfish_css::split_ws_top;

use crate::grammar::length;
use crate::ComputedStyle;

/// `words` in the order of `slots`, each of which takes one of its words.
fn ordered(words: &[&str], slots: &[&[&str]]) -> Option<String> {
    let mut found = vec![None; slots.len()];
    for w in words {
        let i = slots.iter().position(|s| s.contains(w))?;
        if found[i].replace(*w).is_some() {
            return None;
        }
    }
    let all: Vec<_> = found.into_iter().flatten().collect();
    (!all.is_empty()).then(|| all.join(" "))
}

fn one_of_align(word: &str) -> bool {
    ["none", "start", "end", "center"].contains(&word)
}

/// `value` of `prop` as CSSOM writes it. `None`: not a property of here; `Some(None)`: not a
/// value of it.
pub fn specified(prop: &str, value: &str) -> Option<Option<String>> {
    // E218-M1
    if let Some(v) = crate::clamp::specified(prop, value) {
        return Some(v);
    }
    if prop == "margin-trim" {
        return Some(crate::margin_trim::specified(value)); // E220-M1
    }
    if let Some(v) = crate::text_box::specified(prop, value) {
        return Some(v); // E219-M1
    }
    let lower = value.to_ascii_lowercase();
    let words = &split_ws_top(&lower)[..];
    let one = |of: &[&str]| matches!(words, [w] if of.contains(w)).then(|| lower.trim().to_string());
    let size = |w: &str, pct: bool| match w {
        "0" => Some("0px".to_string()),
        w => (length(w, false, pct) == Some(true)).then(|| w.to_string()),
    };
    let sized = |word: &[&str]| one(word).or_else(|| if let [w] = words { size(w, true) } else { None });
    Some(match prop {
        // E226-M1
        "scroll-snap-align" => match words {
            [a] => one_of_align(a).then(|| a.to_string()),
            [a, b] => (one_of_align(a) && one_of_align(b)).then(|| if a == b { a.to_string() } else { format!("{a} {b}") }),
            _ => None,
        },
        "scroll-snap-stop" => one(&["normal", "always"]),
        "scroll-snap-type" => one(&["none"]).or_else(|| match words {
            [axis, rest @ ..] if ["x", "y", "block", "inline", "both"].contains(axis) => match rest {
                [] | ["proximity"] => Some(axis.to_string()),
                ["mandatory"] => Some(format!("{axis} mandatory")),
                _ => None,
            },
            _ => None,
        }),
        // E225-M1
        "container-type" => one(&["normal"]).or_else(|| ordered(words, &[&["size", "inline-size"], &["scroll-state"], &["anchored"]])),
        "ruby-align" => one(&["space-around", "start", "center", "space-between"]),
        "ruby-position" => one(&["over", "under", "inter-character", "alternate"]),
        // (`none` is the old name of `spaces`.)
        "ruby-overhang" => one(&["auto", "spaces", "none"]).map(|v| if v == "none" { "spaces".into() } else { v }),
        "text-decoration-line" => one(&["none", "spelling-error", "grammar-error"])
            .or_else(|| ordered(words, &[&["underline"], &["overline"], &["line-through"], &["blink"]])),
        "text-decoration-style" => one(&["solid", "double", "dotted", "dashed", "wavy"]),
        "text-decoration-skip-ink" => one(&["auto", "none", "all"]),
        "text-decoration-skip-spaces" => one(&["none", "all"]).or_else(|| ordered(words, &[&["start"], &["end"]])),
        "text-decoration-inset" => one(&["auto"]).or_else(|| match words {
            [a] => size(a, false),
            [a, b] => {
                let (a, b) = (size(a, false)?, size(b, false)?);
                Some(if a == b { a } else { format!("{a} {b}") })
            }
            _ => None,
        }),
        "text-decoration-thickness" => sized(&["auto", "from-font"]),
        "text-underline-offset" => sized(&["auto"]),
        "text-underline-position" => {
            one(&["auto"]).or_else(|| ordered(words, &[&["from-font", "under"], &["left", "right"]]))
        }
        // E237-M1
        "text-align-last" => one(&["auto", "start", "end", "left", "right", "center", "justify", "match-parent"]),
        "text-justify" => one(&["auto", "none", "inter-word", "inter-character", "distribute"]),
        "text-indent" => {
            let (on, sizes): (Vec<_>, Vec<_>) = words.iter().partition(|w| ["hanging", "each-line"].contains(w));
            let [one] = sizes[..] else { return Some(None) };
            let on = if on.is_empty() { Some(String::new()) } else { ordered(&on, &[&["hanging"], &["each-line"]]) };
            size(one, true).zip(on).map(|(s, on)| format!("{s} {on}").trim_end().to_string())
        }
        "text-transform" => one(&["none", "math-auto"]).or_else(|| {
            ordered(words, &[&["capitalize", "uppercase", "lowercase"], &["full-width"], &["full-size-kana"]])
        }),
        "letter-spacing" | "word-spacing" => sized(&["normal"]),
        "line-break" => one(&["auto", "loose", "normal", "strict", "anywhere"]),
        // shortcut: no `auto-phrase`, which needs a dictionary of Japanese; add it with one.
        "word-break" => one(&["normal", "break-all", "keep-all", "manual", "break-word"]),
        "word-space-transform" => one(&["none", "space", "ideographic-space"]),
        "white-space" => one(&["normal", "pre", "nowrap", "pre-wrap", "pre-line", "break-spaces"]).or_else(|| {
            let collapse = ["collapse", "preserve", "preserve-breaks", "break-spaces"];
            let v = ordered(words, &[&collapse, &["wrap", "nowrap"]])?;
            let (c, wrap) = v.split_once(' ').unwrap_or(if v.ends_with("wrap") { ("collapse", &v) } else { (&v, "wrap") });
            Some(white_space(c, wrap))
        }),
        "hyphens" => one(&["none", "manual", "auto"]),
        "hyphenate-character" => one(&["auto"]).or_else(|| match &starfish_css::parse_component_values(value)[..] {
            [starfish_css::Component::Str(s)] => Some(crate::serialize::quoted(s)),
            _ => None,
        }),
        "hanging-punctuation" => one(&["none"]).or_else(|| {
            ordered(words, &[&["first"], &["force-end", "allow-end"], &["last"]])?;
            Some(words.join(" "))
        }),
        "text-autospace" => one(&["normal", "no-autospace", "auto"]).or_else(|| {
            let v = ordered(words, &[&["ideograph-alpha"], &["ideograph-numeric"], &["punctuation"], &["insert", "replace"]])?;
            (!matches!(&*v, "insert" | "replace")).then_some(v)
        }),
        "text-group-align" => one(&["none", "start", "end", "left", "right", "center"]),
        "text-emphasis-position" => one(&["auto"]).or_else(|| {
            let v = ordered(words, &[&["over", "under"], &["left", "right"]])?;
            let v = v.strip_suffix(" right").unwrap_or(&v);
            (!matches!(v, "left" | "right")).then(|| v.to_string())
        }),
        _ => return None,
    })
}

/// Whether the engine has a value of its own for `value` (written as above).
pub(crate) fn known(prop: &str, value: &str) -> bool {
    match prop {
        "text-decoration-line" => !["blink", "error"].iter().any(|w| value.contains(w)),
        "text-decoration-skip-ink" => value != "all",
        "text-decoration-inset" => value == "0px",
        "text-decoration-thickness" | "text-underline-offset" => value == "0%" || value != "from-font" && !value.contains('%'),
        "letter-spacing" | "word-spacing" => !value.contains('%'),
        "text-autospace" => value == "no-autospace",
        "word-space-transform" | "text-group-align" => value == "none",
        "text-underline-position" => value != "from-font" && !value.contains(' '),
        _ => false,
    }
}

/// E237-M1: `white-space` of its two longhands.
pub(crate) fn white_space(collapse: &str, wrap: &str) -> String {
    match (collapse, wrap) {
        ("collapse", "wrap") => "normal".into(),
        ("collapse", _) => "nowrap".into(),
        ("preserve", "wrap") => "pre-wrap".into(),
        ("preserve", _) => "pre".into(),
        ("preserve-breaks", "wrap") => "pre-line".into(),
        (c, "wrap") => c.into(),
        (c, w) => format!("{c} {w}"),
    }
}

impl ComputedStyle {
    /// `text-decoration-inset`, at the start and at the end of the line.
    pub fn decoration_inset(&self) -> [f32; 2] {
        let Some(v) = self.kept("text-decoration-inset") else { return [0.0; 2] };
        if v == "auto" {
            // Enough to tell two lines beside each other apart.
            return [(self.font_size / 16.0).max(1.0); 2];
        }
        let mut px = v.split(' ').map(|l| l.strip_suffix("px").and_then(|l| l.parse().ok()).unwrap_or(0.0));
        let start = px.next().unwrap_or(0.0);
        [start, px.next().unwrap_or(start)]
    }

    /// E237-M9: `text-group-align`, `None` for `none`.
    pub fn text_group_align(&self) -> Option<&str> {
        self.kept("text-group-align")
    }

    /// E237-M5: `word-space-transform`: for spaces, `Some(true)`: ideographic ones.
    pub fn word_space(&self) -> Option<bool> {
        self.kept("word-space-transform").map(|v| v == "ideographic-space" || self.text_forms[0])
    }

    /// E237-M3: `text-autospace`; `None`: `no-autospace`, which it is at first in browsers.
    pub fn text_autospace(&self) -> Option<&str> {
        self.kept("text-autospace")
    }

    /// `text-combine-upright: all`
    pub fn text_combined(&self) -> bool {
        self.kept("text-combine-upright") == Some("all")
    }

    /// `box-decoration-break: clone`
    pub fn cloned_edges(&self) -> bool {
        self.kept("box-decoration-break") == Some("clone")
    }

    /// `text-decoration-skip-spaces`: at the start of a line, at its end, and all.
    pub fn skipped_spaces(&self) -> [bool; 3] {
        match self.kept("text-decoration-skip-spaces") {
            // shortcut: `start end` at first says the specification; so when browsers leave out
            // spaces where nothing asks for it.
            None => [false; 3],
            Some("all") => [true; 3],
            Some(v) => [v.contains("start"), v.contains("end"), false],
        }
    }

    /// `text-decoration-skip-ink: all`
    pub fn skips_all_ink(&self) -> bool {
        self.kept("text-decoration-skip-ink") == Some("all")
    }

    /// Whether the thickness, and the place, of its lines are those its font has.
    pub(crate) fn lines_from_font(&self) -> (bool, bool) {
        (
            self.kept("text-decoration-thickness") == Some("from-font"),
            self.kept("text-underline-position").is_some_and(|v| v.starts_with("from-font")),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_in_their_order() {
        let of = |p, v| specified(p, v).unwrap();
        assert_eq!(of("text-decoration-line", "blink underline").as_deref(), Some("underline blink"));
        assert_eq!(of("text-decoration-line", "underline underline"), None);
        assert_eq!(of("text-emphasis-position", "right under").as_deref(), Some("under"));
        assert_eq!(of("text-emphasis-position", "left"), None);
        assert_eq!(of("text-decoration-inset", "0 0px").as_deref(), Some("0px"));
        assert_eq!(of("text-decoration-inset", "1px 2%"), None);
        assert_eq!(of("text-underline-position", "under from-font"), None);
        assert_eq!(specified("color", "red"), None);
    }
}
