//! E108-M3: the shorthands of a declaration block (`el.style`): the longhands
//! each sets, a value split into theirs, and theirs written back as one, the
//! way Chrome does.

use std::collections::HashMap;
use std::sync::LazyLock;

use starfish_css::split_ws_top;

const SIDES: [&str; 4] = ["top", "right", "bottom", "left"];

macro_rules! names {
    ($($n:literal),* $(,)?) => { &[$($n),*] };
}

/// The longhands shorthand `name` sets, in Chrome's order.
pub fn longhands(name: &str) -> Option<&'static [&'static str]> {
    Some(match name {
        "margin" => names!["margin-top", "margin-right", "margin-bottom", "margin-left"],
        "padding" => names!["padding-top", "padding-right", "padding-bottom", "padding-left"],
        "inset" => names!["top", "right", "bottom", "left"],
        "scroll-margin" => names!["scroll-margin-top", "scroll-margin-right", "scroll-margin-bottom", "scroll-margin-left"],
        "scroll-padding" => names!["scroll-padding-top", "scroll-padding-right", "scroll-padding-bottom", "scroll-padding-left"],
        "border-width" => names!["border-top-width", "border-right-width", "border-bottom-width", "border-left-width"],
        "border-style" => names!["border-top-style", "border-right-style", "border-bottom-style", "border-left-style"],
        "border-color" => names!["border-top-color", "border-right-color", "border-bottom-color", "border-left-color"],
        "border-top" => names!["border-top-width", "border-top-style", "border-top-color"],
        "border-right" => names!["border-right-width", "border-right-style", "border-right-color"],
        "border-bottom" => names!["border-bottom-width", "border-bottom-style", "border-bottom-color"],
        "border-left" => names!["border-left-width", "border-left-style", "border-left-color"],
        "border" => names![
            "border-top-width", "border-right-width", "border-bottom-width", "border-left-width",
            "border-top-style", "border-right-style", "border-bottom-style", "border-left-style",
            "border-top-color", "border-right-color", "border-bottom-color", "border-left-color",
            "border-image-source", "border-image-slice", "border-image-width", "border-image-outset", "border-image-repeat",
        ],
        // E231-M4
        "border-image" => names!["border-image-source", "border-image-slice", "border-image-width", "border-image-outset", "border-image-repeat"],
        "border-radius" => names!["border-top-left-radius", "border-top-right-radius", "border-bottom-right-radius", "border-bottom-left-radius"],
        "outline" => names!["outline-color", "outline-style", "outline-width"],
        // E214-M1
        "column-rule" => names!["column-rule-width", "column-rule-style", "column-rule-color"],
        "row-rule" => names!["row-rule-width", "row-rule-style", "row-rule-color"],
        "rule" => names!["column-rule-width", "column-rule-style", "column-rule-color", "row-rule-width", "row-rule-style", "row-rule-color"],
        "rule-width" => names!["column-rule-width", "row-rule-width"],
        "rule-style" => names!["column-rule-style", "row-rule-style"],
        "rule-color" => names!["column-rule-color", "row-rule-color"],
        "rule-break" => names!["column-rule-break", "row-rule-break"],
        "rule-visibility-items" => names!["column-rule-visibility-items", "row-rule-visibility-items"],
        "column-rule-inset" => names!["column-rule-inset-cap-start", "column-rule-inset-cap-end", "column-rule-inset-junction-start", "column-rule-inset-junction-end"],
        "row-rule-inset" => names!["row-rule-inset-cap-start", "row-rule-inset-cap-end", "row-rule-inset-junction-start", "row-rule-inset-junction-end"],
        "rule-inset" => names!["column-rule-inset-cap-start", "column-rule-inset-cap-end", "column-rule-inset-junction-start", "column-rule-inset-junction-end", "row-rule-inset-cap-start", "row-rule-inset-cap-end", "row-rule-inset-junction-start", "row-rule-inset-junction-end"],
        "column-rule-inset-cap" => names!["column-rule-inset-cap-start", "column-rule-inset-cap-end"],
        "row-rule-inset-cap" => names!["row-rule-inset-cap-start", "row-rule-inset-cap-end"],
        "rule-inset-cap" => names!["column-rule-inset-cap-start", "column-rule-inset-cap-end", "row-rule-inset-cap-start", "row-rule-inset-cap-end"],
        "column-rule-inset-junction" => names!["column-rule-inset-junction-start", "column-rule-inset-junction-end"],
        "row-rule-inset-junction" => names!["row-rule-inset-junction-start", "row-rule-inset-junction-end"],
        "rule-inset-junction" => names!["column-rule-inset-junction-start", "column-rule-inset-junction-end", "row-rule-inset-junction-start", "row-rule-inset-junction-end"],
        "column-rule-inset-start" => names!["column-rule-inset-cap-start", "column-rule-inset-junction-start"],
        "row-rule-inset-start" => names!["row-rule-inset-cap-start", "row-rule-inset-junction-start"],
        "rule-inset-start" => names!["column-rule-inset-cap-start", "column-rule-inset-junction-start", "row-rule-inset-cap-start", "row-rule-inset-junction-start"],
        "column-rule-inset-end" => names!["column-rule-inset-cap-end", "column-rule-inset-junction-end"],
        "row-rule-inset-end" => names!["row-rule-inset-cap-end", "row-rule-inset-junction-end"],
        "rule-inset-end" => names!["column-rule-inset-cap-end", "column-rule-inset-junction-end", "row-rule-inset-cap-end", "row-rule-inset-junction-end"],
        "line-clamp" | "-webkit-line-clamp" => &crate::clamp::LONGHANDS, // E218-M1
        "text-box" => &crate::text_box::LONGHANDS, // E219-M1
        "text-spacing" => names!["text-autospace", "text-spacing-trim"], // E237-M1
        "columns" => names!["column-width", "column-count", "column-height", "column-wrap"],
        "flex" => names!["flex-grow", "flex-shrink", "flex-basis"],
        "flex-flow" => names!["flex-direction", "flex-wrap"],
        "position-try" => names!["position-try-order", "position-try-fallbacks"], // E227-M4
        "gap" => names!["row-gap", "column-gap"],
        "place-content" => names!["align-content", "justify-content"],
        "place-items" => names!["align-items", "justify-items"],
        "place-self" => names!["align-self", "justify-self"],
        "overflow" => names!["overflow-x", "overflow-y"],
        "list-style" => names!["list-style-position", "list-style-image", "list-style-type"],
        "text-decoration" => names!["text-decoration-line", "text-decoration-thickness", "text-decoration-style", "text-decoration-color"],
        "background" => names![
            "background-image", "background-position-x", "background-position-y", "background-size", "background-repeat",
            "background-attachment", "background-origin", "background-clip", "background-color",
        ],
        "background-position" => names!["background-position-x", "background-position-y"],
        "transition" => names!["transition-behavior", "transition-duration", "transition-timing-function", "transition-delay", "transition-property"],
        "animation" => names![
            "animation-duration", "animation-timing-function", "animation-delay", "animation-iteration-count",
            "animation-direction", "animation-fill-mode", "animation-play-state", "animation-name",
        ],
        "grid-area" => names!["grid-row-start", "grid-column-start", "grid-row-end", "grid-column-end"],
        "grid-template" => names!["grid-template-rows", "grid-template-columns", "grid-template-areas"],
        "grid" => names![
            "grid-template-rows", "grid-template-columns", "grid-template-areas", "grid-auto-rows", "grid-auto-columns", "grid-auto-flow",
        ],
        "grid-row" => names!["grid-row-start", "grid-row-end"],
        "grid-column" => names!["grid-column-start", "grid-column-end"],
        "font" => names![
            "font-style", "font-variant-caps", "font-variant-ligatures", "font-variant-numeric", "font-variant-east-asian",
            "font-variant-alternates", "font-size-adjust", "font-language-override", "font-kerning", "font-optical-sizing",
            "font-feature-settings", "font-variation-settings", "font-variant-position", "font-variant-emoji",
            "font-weight", "font-stretch", "font-size", "line-height", "font-family",
        ],
        "margin-block" => names!["margin-block-start", "margin-block-end"],
        "margin-inline" => names!["margin-inline-start", "margin-inline-end"],
        "padding-block" => names!["padding-block-start", "padding-block-end"],
        "padding-inline" => names!["padding-inline-start", "padding-inline-end"],
        "inset-block" => names!["inset-block-start", "inset-block-end"],
        "inset-inline" => names!["inset-inline-start", "inset-inline-end"],
        "scroll-margin-block" => names!["scroll-margin-block-start", "scroll-margin-block-end"],
        "scroll-margin-inline" => names!["scroll-margin-inline-start", "scroll-margin-inline-end"],
        "scroll-padding-block" => names!["scroll-padding-block-start", "scroll-padding-block-end"],
        "scroll-padding-inline" => names!["scroll-padding-inline-start", "scroll-padding-inline-end"],
        _ => return None,
    })
}

/// The shorthands that set `longhand`, the widest first.
pub fn of(longhand: &str) -> &'static [&'static str] {
    // E171-M3: by longhand: each write of a `style` asks for all it has.
    static BY_LONGHAND: LazyLock<HashMap<&str, Vec<&str>>> = LazyLock::new(|| {
        let mut all = ALL.to_vec();
        all.sort_by_key(|s| std::cmp::Reverse(longhands(s).map_or(0, |l| l.len())));
        let mut map: HashMap<_, Vec<_>> = HashMap::new();
        for sh in all {
            longhands(sh).into_iter().flatten().for_each(|l| map.entry(*l).or_default().push(sh));
        }
        map
    });
    BY_LONGHAND.get(longhand).map_or(&[], |v| v)
}

/// `columns` as text; empty with a `column-wrap`, which it cannot tell.
pub(crate) fn columns(get: &dyn Fn(&str) -> String) -> String {
    let [w, c, h, wrap] = ["column-width", "column-count", "column-height", "column-wrap"].map(|n| {
        let v = get(n);
        if v == "initial" { "auto".to_string() } else { v }
    });
    let columns = match (w.as_str(), c.as_str()) {
        (w, "auto") => w.to_string(),
        ("auto", c) => c.to_string(),
        (w, c) => format!("{w} {c}"),
    };
    match (wrap.as_str(), h.as_str()) {
        ("auto", "auto") => columns,
        ("auto", h) => format!("{columns} / {h}"),
        _ => String::new(),
    }
}

const ALL: &[&str] = &[
    "margin", "padding", "inset", "scroll-margin", "scroll-padding", "border-width", "border-style", "border-color",
    "border-top", "border-right", "border-bottom", "border-left", "border", "border-image", "border-radius", "outline", "column-rule", "row-rule", "rule", "rule-width", "rule-style", "rule-color", "rule-break", "rule-visibility-items", "column-rule-inset", "row-rule-inset", "rule-inset", "column-rule-inset-cap", "row-rule-inset-cap", "rule-inset-cap", "column-rule-inset-junction", "row-rule-inset-junction", "rule-inset-junction", "column-rule-inset-start", "row-rule-inset-start", "rule-inset-start", "column-rule-inset-end", "row-rule-inset-end", "rule-inset-end",
    "columns", "line-clamp", "text-box", "text-spacing", "position-try", "flex", "flex-flow", "gap", "place-content", "place-items", "place-self", "overflow", "list-style",
    "text-decoration", "background", "background-position", "transition", "animation", "grid", "grid-template", "grid-area", "grid-row",
    "grid-column", "font", "margin-block", "margin-inline", "padding-block", "padding-inline", "inset-block", "inset-inline",
    "scroll-margin-block", "scroll-margin-inline", "scroll-padding-block", "scroll-padding-inline",
];

/// The parts of `border-image`, with their initial values.
const IMAGE: [(&str, &str); 5] = [("source", "none"), ("slice", "100%"), ("width", "1"), ("outset", "0"), ("repeat", "stretch")];

/// E231-M4: `url(a) 30 / 1px round` → its five values.
fn border_image(v: &str) -> Option<Vec<String>> {
    let (mut source, mut repeat) = (None, Vec::new());
    // The slice, the width and the outset, by the slashes before them.
    let mut sizes: [Vec<&str>; 3] = Default::default();
    let mut at = 0;
    for t in split_ws_top(v) {
        let lower = t.to_ascii_lowercase();
        match &*lower {
            "/" if at < 2 && !sizes[0].is_empty() => at += 1,
            "stretch" | "repeat" | "round" | "space" if repeat.len() < 2 => repeat.push(lower),
            "fill" if at == 0 => sizes[0].push(t),
            "auto" if at == 1 => sizes[1].push(t),
            _ if is_length(t) => sizes[at].push(t),
            _ if source.is_none() && (lower == "none" || lower.contains('(')) => source = Some(t.to_string()),
            _ => return None,
        }
    }
    if at > 0 && sizes[at].is_empty() || sizes.iter().any(|s| s.len() > 5) {
        return None;
    }
    let sizes = sizes.into_iter().zip(&IMAGE[1..4]).map(|(s, (_, initial))| if s.is_empty() { initial.to_string() } else { s.join(" ") });
    let mut out = vec![source.unwrap_or_else(|| "none".into())];
    out.extend(sizes);
    out.push(if repeat.is_empty() { "stretch".into() } else { repeat.join(" ") });
    Some(out)
}

fn is_length(t: &str) -> bool {
    let t = t.to_ascii_lowercase();
    t.starts_with(|c: char| c.is_ascii_digit() || matches!(c, '.' | '-' | '+'))
        || ["calc(", "min(", "max(", "clamp(", "var(", "env("].iter().any(|f| t.starts_with(f))
}

fn is_color(t: &str) -> bool {
    crate::grammar::color(&t.to_ascii_lowercase())
}

/// A colour as a declaration keeps it (`#fff` → `rgb(255, 255, 255)`).
fn color(t: &str) -> String {
    starfish_css::serialize_specified_color(t).unwrap_or_else(|| t.to_string())
}

/// `0` → `0px`.
fn zero(t: &str) -> String {
    if t == "0" { "0px".into() } else { t.to_string() }
}

/// `center/cover` → `center / cover`: a `/` outside parentheses as a token.
fn slashes(v: &str) -> String {
    let mut out = String::new();
    let mut depth = 0;
    for c in v.chars() {
        match c {
            '(' => depth += 1,
            ')' => depth -= 1,
            '/' if depth == 0 => {
                out.push_str(" / ");
                continue;
            }
            _ => {}
        }
        out.push(c);
    }
    out
}

fn zero_time(t: &str) -> bool {
    t.trim_end_matches("ms").trim_end_matches('s').parse::<f32>().is_ok_and(|n| n == 0.0)
}

const LINE_STYLES: &[&str] = &["none", "hidden", "dotted", "dashed", "solid", "double", "groove", "ridge", "inset", "outset", "auto"];

/// Split at the commas that are not in parentheses.
pub(crate) fn commas(v: &str) -> Vec<&str> {
    let (mut out, mut depth, mut last) = (Vec::new(), 0, 0);
    for (i, c) in v.char_indices() {
        match c {
            '(' => depth += 1,
            ')' => depth -= 1,
            ',' if depth == 0 => {
                out.push(v[last..i].trim());
                last = i + 1;
            }
            _ => {}
        }
    }
    out.push(v[last..].trim());
    out
}

/// `url(a.png)` → `url("a.png")`, as Chrome keeps it.
fn url(t: &str) -> String {
    match t.strip_prefix("url(").and_then(|r| r.strip_suffix(')')) {
        Some(u) => {
            let u = u.trim().trim_matches(|c| c == '"' || c == '\'');
            format!("url(\"{u}\")")
        }
        None => t.to_string(),
    }
}

/// `1px 2px` for four sides.
fn sides(v: &str) -> Option<[String; 4]> {
    let t = split_ws_top(v);
    let [a, b, c, d] = match t.as_slice() {
        [a] => [a, a, a, a],
        [a, b] => [a, b, a, b],
        [a, b, c] => [a, b, c, b],
        [a, b, c, d] => [a, b, c, d],
        _ => return None,
    };
    Some([a, b, c, d].map(|s| s.to_string()))
}

/// A width, a style and a color in any order, each at most once.
pub(crate) fn line(v: &str, initial: [&str; 3]) -> Option<[String; 3]> {
    let mut out: [Option<String>; 3] = [None, None, None];
    for t in split_ws_top(v) {
        let lower = t.to_ascii_lowercase();
        let (k, v) = if LINE_STYLES.contains(&lower.as_str()) {
            (1, lower)
        } else if is_length(t) || matches!(lower.as_str(), "thin" | "medium" | "thick") {
            (0, zero(t))
        } else if is_color(t) {
            (2, color(t))
        } else {
            return None;
        };
        if out[k].replace(v).is_some() {
            return None;
        }
    }
    Some([0, 1, 2].map(|k| out[k].clone().unwrap_or_else(|| initial[k].to_string())))
}

fn is_time(t: &str) -> bool {
    let t = t.to_ascii_lowercase();
    (t.ends_with("ms") || t.ends_with('s')) && t[..t.len() - if t.ends_with("ms") { 2 } else { 1 }].parse::<f32>().is_ok()
}

fn is_easing(t: &str) -> bool {
    let t = t.to_ascii_lowercase();
    matches!(t.as_str(), "ease" | "linear" | "ease-in" | "ease-out" | "ease-in-out" | "step-start" | "step-end")
        || ["cubic-bezier(", "steps(", "linear("].iter().any(|f| t.starts_with(f))
}

/// `.5s` → `0.5s`.
fn time(t: &str) -> String {
    let t = t.to_ascii_lowercase();
    match t.strip_suffix("ms") {
        Some(n) => n.parse::<f32>().map_or(t.clone(), |n| crate::serialize::num(n) + "ms"),
        None => t[..t.len() - 1].parse::<f32>().map_or(t.clone(), |n| crate::serialize::num(n) + "s"),
    }
}

/// `value` of shorthand `name` as its longhands' values: `None` when it is
/// not one or the value is not split here (keep it whole), empty when a
/// longhand's value is invalid for it (the declaration is dropped).
pub fn expand(name: &str, value: &str) -> Option<Vec<(&'static str, String)>> {
    let longhands = split(name, value)?;
    // The ones split by position alone take any token: ask the engine.
    // shortcut: the others are checked by their own parsers, not the engine's,
    // upgrade when one lets an invalid value through.
    let checked = matches!(
        name,
        "margin" | "padding" | "inset" | "scroll-margin" | "scroll-padding" | "border-width" | "border-style" | "border-color"
            | "gap" | "place-content" | "place-items" | "place-self" | "overflow" | "margin-block" | "margin-inline"
            | "padding-block" | "padding-inline" | "inset-block" | "inset-inline" | "scroll-margin-block" | "scroll-margin-inline" | "scroll-padding-block" | "scroll-padding-inline" | "background-position"
    );
    // An initial value is valid (the engine's probe cannot see it change).
    let initial = |n: &str, v: &str| v == "initial" || crate::serialize::initial(n) == Some(v);
    let invalid = |(n, v): &(&str, String)| !initial(n, v) && crate::declaration_valid(n, v) == Some(false);
    Some(if checked && longhands.iter().any(invalid) { Vec::new() } else { longhands })
}

fn split(name: &str, value: &str) -> Option<Vec<(&'static str, String)>> {
    let names = longhands(name)?;
    let v = value.trim();
    let lower = v.to_ascii_lowercase();
    if matches!(lower.as_str(), "inherit" | "initial" | "unset" | "revert" | "revert-layer" | "revert-rule") {
        return Some(names.iter().map(|n| (*n, lower.clone())).collect());
    }
    let all = |vals: Vec<String>| Some(names.iter().copied().zip(vals).collect::<Vec<_>>());
    let t = split_ws_top(v);
    match name {
        n if crate::gap_rules::is(n) => crate::gap_rules::expand(n, v), // E214-M1
        "margin" | "padding" | "inset" | "scroll-margin" | "scroll-padding" | "border-width" | "border-style" | "border-color" => {
            let s = sides(v)?;
            let s = s.map(|x| if x == "0" { "0px".into() } else if name == "border-style" { x.to_ascii_lowercase() } else { x });
            all(s.to_vec())
        }
        "border-top" | "border-right" | "border-bottom" | "border-left" => {
            all(line(v, ["medium", "none", "currentcolor"])?.to_vec())
        }
        "border" => {
            let [w, s, c] = line(v, ["medium", "none", "currentcolor"])?;
            let mut out = Vec::new();
            for x in [w, s, c] {
                out.extend([x.clone(), x.clone(), x.clone(), x]);
            }
            out.extend(["none", "100%", "1", "0", "stretch"].map(String::from));
            all(out)
        }
        "border-image" => all(border_image(v)?),
        "outline" => {
            let [w, s, c] = line(v, ["initial", "initial", "initial"])?;
            all(vec![c, s, w])
        }
        "border-radius" => {
            let (h, vv) = v.split_once('/').map_or((v, None), |(a, b)| (a.trim(), Some(b.trim())));
            let h = sides(h)?;
            let vv = vv.map(sides).unwrap_or_else(|| Some(h.clone()))?;
            // `1px 2px 3px` is top-left, top-right and bottom-left, bottom-right.
            let corner = |s: &[String; 4], i: usize| s[[0, 1, 2, 3][i]].clone();
            all((0..4).map(|i| if corner(&h, i) == corner(&vv, i) { corner(&h, i) } else { format!("{} {}", corner(&h, i), corner(&vv, i)) }).collect())
        }
        "line-clamp" | "-webkit-line-clamp" => all(crate::clamp::expand(name, v)?),
        "text-box" => all(crate::text_box::expand(v)?),
        // E237-M1: `none | auto | <spacing-trim> || <autospace>`; `normal` is of either.
        "text-spacing" => match lower.as_str() {
            "none" => all(vec!["no-autospace".into(), "space-all".into()]),
            "auto" => all(vec!["auto".into(), "auto".into()]),
            _ => {
                let (mut space, mut trim, mut normal) = (Vec::new(), None, 0);
                for w in split_ws_top(&lower) {
                    match w {
                        "normal" => normal += 1,
                        "space-all" | "space-first" | "trim-start" | "trim-both" | "trim-all" if trim.is_none() => trim = Some(w),
                        "auto" => return None,
                        _ => space.push(w),
                    }
                }
                if normal + usize::from(trim.is_some()) + usize::from(!space.is_empty()) > 2 {
                    return None;
                }
                let space = match space.is_empty() {
                    true => "normal".into(),
                    false => crate::text_lines::specified("text-autospace", &space.join(" "))??,
                };
                all(vec![space, trim.unwrap_or("normal").into()])
            }
        },
        "position-try" => all(crate::anchor::expand(v)?),
        "columns" => {
            let (v, height) = v.split_once('/').map_or((v, "auto"), |(v, h)| (v, h.trim()));
            let t = split_ws_top(v);
            if t.is_empty() || t.len() > 2 || crate::grammar::check("column-height", height) != Some(true) {
                return None;
            }
            let (mut w, mut c) = (None, None);
            for x in &t {
                if x.eq_ignore_ascii_case("auto") {
                    continue;
                }
                let slot = match x.parse::<u32>() {
                    Ok(n) if n > 0 => &mut c,
                    _ if crate::grammar::check("column-width", x) == Some(true) => &mut w,
                    _ => return None,
                };
                if slot.replace(zero(x)).is_some() {
                    return None;
                }
            }
            all(vec![w.unwrap_or_else(|| "auto".into()), c.unwrap_or_else(|| "auto".into()), zero(height), "auto".into()])
        }
        "flex" => {
            if matches!(t.as_slice(), [n] if n.eq_ignore_ascii_case("none")) {
                return all(["0", "0", "auto"].map(String::from).to_vec());
            }
            if matches!(t.as_slice(), [n] if n.eq_ignore_ascii_case("auto")) {
                return all(["1", "1", "auto"].map(String::from).to_vec());
            }
            // E113-M2: the basis may come first; a basis of `0` is `0px`.
            let (factors, basis) = crate::grammar::flex_parts(&t)?;
            let basis = match basis {
                Some("0") => "0px".to_string(),
                Some(b) => b.to_string(),
                None => "0%".to_string(),
            };
            all(vec![factors.first().map_or("1", |g| g).to_string(), factors.get(1).map_or("1", |s| s).to_string(), basis])
        }
        "flex-flow" => {
            let (mut d, mut w) = (None, None);
            for x in &t {
                let x = x.to_ascii_lowercase();
                if ["row", "row-reverse", "column", "column-reverse"].contains(&x.as_str()) { d = Some(x) } else if ["nowrap", "wrap", "wrap-reverse"].contains(&x.as_str()) { w = Some(x) } else { return None }
            }
            all(vec![d.unwrap_or_else(|| "row".into()), w.unwrap_or_else(|| "nowrap".into())])
        }
        "place-content" | "place-items" | "place-self" => {
            // Values of one or two words: `first baseline`, `safe center`.
            let mut vals: Vec<String> = Vec::new();
            let mut i = 0;
            while i < t.len() {
                let l = t[i].to_ascii_lowercase();
                let pair = matches!(l.as_str(), "first" | "last" | "safe" | "unsafe") && i + 1 < t.len();
                vals.push(match (pair, l.as_str()) {
                    (true, "first") => "baseline".into(), // as Chrome keeps it
                    (true, _) => format!("{l} {}", t[i + 1].to_ascii_lowercase()),
                    _ => l,
                });
                i += 1 + pair as usize;
            }
            // `left` and `right` are of the inline axis only.
            let bad = |v: &str| v.parse::<f32>().is_ok() || is_length(v) || v.ends_with("left") || v.ends_with("right");
            match vals.as_slice() {
                // E203-M4: a baseline is of the block axis only.
                [a] if name == "place-content" && a.ends_with("baseline") => all(vec![a.clone(), "start".into()]),
                [a] if !bad(a) => all(vec![a.clone(), a.clone()]),
                [a, b] if !bad(a) && !is_length(b) => all(vec![a.clone(), b.clone()]),
                _ => Some(Vec::new()),
            }
        }
        "gap" | "overflow" | "margin-block" | "margin-inline" | "padding-block"
        | "padding-inline" | "inset-block" | "inset-inline" | "scroll-margin-block" | "scroll-margin-inline" | "scroll-padding-block" | "scroll-padding-inline" | "background-position" => match t.as_slice() {
            [a] => all(vec![a.to_string(), a.to_string()]),
            [a, b] => all(vec![a.to_string(), b.to_string()]),
            _ => None,
        },
        "list-style" => {
            let (mut p, mut i, mut ty, mut nones) = (None, None, None, 0);
            for x in &t {
                let l = x.to_ascii_lowercase();
                let image = l.starts_with("url(") || ["gradient(", "image(", "image-set(", "cross-fade("].iter().any(|f| l.contains(f));
                let again = match &*l {
                    "none" => { nones += 1; false }
                    "inside" | "outside" => p.replace(l).is_some(),
                    _ if image => i.replace(url(x)).is_some(),
                    _ => ty.replace(x.to_string()).is_some(),
                };
                if again { return None }
            }
            // E236-M3: for the type, for the image, or for both.
            if nones > usize::from(ty.is_none()) + usize::from(i.is_none()) { return None }
            if nones > 0 { ty.get_or_insert("none".into()); }
            let init = || "initial".to_string();
            all(vec![p.unwrap_or_else(init), i.unwrap_or_else(init), ty.unwrap_or_else(init)])
        }
        "text-decoration" => {
            let (mut lines, mut th, mut st, mut co) = (Vec::new(), None, None, None);
            for (i, x) in t.iter().enumerate() {
                let l = x.to_ascii_lowercase();
                let line = |l: &str| ["underline", "overline", "line-through", "blink", "none", "spelling-error", "grammar-error"].contains(&l);
                let before = if line(&l) {
                    // (The words of the lines are together.)
                    let apart = !lines.is_empty() && !line(&t[i - 1].to_ascii_lowercase());
                    lines.push(l);
                    if apart { return None }
                    None
                } else if ["solid", "double", "dotted", "dashed", "wavy"].contains(&l.as_str()) {
                    st.replace(l)
                } else if is_length(x) || l == "auto" || l == "from-font" {
                    th.replace(crate::text_lines::specified("text-decoration-thickness", x)??)
                } else if is_color(x) {
                    co.replace(color(x))
                } else {
                    return None;
                };
                if before.is_some() { return None }
            }
            let lines = match lines.is_empty() {
                true => lines,
                false => vec![crate::text_lines::specified("text-decoration-line", &lines.join(" "))??],
            };
            let init = || "initial".to_string();
            all(vec![if lines.is_empty() { init() } else { lines.join(" ") }, th.unwrap_or_else(init), st.unwrap_or_else(init), co.unwrap_or_else(init)])
        }
        "background" => {
            let layers = commas(v);
            let mut cols: Vec<Vec<String>> = vec![Vec::new(); 9];
            for (n, layer) in layers.iter().enumerate() {
                let mut parts: [Option<String>; 9] = Default::default();
                let layer = slashes(layer);
                let tokens = split_ws_top(&layer);
                let mut k = 0;
                while k < tokens.len() {
                    let x = tokens[k];
                    let l = x.to_ascii_lowercase();
                    if l == "none" || l.starts_with("url(") || l.contains("gradient(") || l.starts_with("image-set(") {
                        parts[0] = Some(url(x));
                    } else if ["repeat", "no-repeat", "repeat-x", "repeat-y", "space", "round"].contains(&l.as_str()) {
                        parts[4] = Some(match &parts[4] { Some(r) => format!("{r} {l}"), None => l });
                    } else if ["scroll", "fixed", "local"].contains(&l.as_str()) {
                        parts[5] = Some(l);
                    } else if ["border-box", "padding-box", "content-box", "text"].contains(&l.as_str()) {
                        if parts[6].is_none() { parts[6] = Some(l.clone()) } else { parts[7] = Some(l) }
                    } else if is_length(x) || ["left", "right", "top", "bottom", "center"].contains(&l.as_str()) {
                        // A position, then `/ size`.
                        let mut pos = vec![x.to_string()];
                        while k + 1 < tokens.len() && tokens[k + 1] != "/" && (is_length(tokens[k + 1]) || ["left", "right", "top", "bottom", "center"].contains(&tokens[k + 1].to_ascii_lowercase().as_str())) {
                            k += 1;
                            pos.push(tokens[k].to_string());
                        }
                        let (px, py) = match pos.as_slice() {
                            [a] if ["top", "bottom"].contains(&a.as_str()) => ("center".to_string(), a.clone()),
                            [a] => (a.clone(), "center".to_string()),
                            [a, b] if ["top", "bottom"].contains(&a.as_str()) || ["left", "right"].contains(&b.as_str()) => (b.clone(), a.clone()),
                            [a, b] => (a.clone(), b.clone()),
                            _ => (pos[..pos.len() / 2].join(" "), pos[pos.len() / 2..].join(" ")),
                        };
                        parts[1] = Some(px);
                        parts[2] = Some(py);
                        if tokens.get(k + 1) == Some(&"/") {
                            let mut size = Vec::new();
                            k += 2;
                            while k < tokens.len() && (is_length(tokens[k]) || ["auto", "cover", "contain"].contains(&tokens[k].to_ascii_lowercase().as_str())) {
                                size.push(tokens[k].to_string());
                                k += 1;
                            }
                            k -= 1;
                            if size.is_empty() {
                                return None;
                            }
                            parts[3] = Some(size.join(" "));
                        }
                    } else if n + 1 == layers.len() && is_color(x) {
                        parts[8] = Some(x.to_string());
                    } else {
                        return None;
                    }
                    k += 1;
                }
                if parts[6].is_some() && parts[7].is_none() {
                    parts[7] = parts[6].clone();
                }
                for (i, p) in parts.into_iter().enumerate().take(8) {
                    cols[i].push(p.unwrap_or_else(|| "initial".into()));
                }
                if n + 1 == layers.len() {
                    let color = split_ws_top(&layer).into_iter().find(|x| is_color(x)).map(color);
                    cols[8].push(color.unwrap_or_else(|| "initial".into()));
                }
            }
            all(cols.into_iter().map(|c| c.join(", ")).collect())
        }
        "transition" => {
            let mut cols: Vec<Vec<String>> = vec![Vec::new(); 5];
            for item in commas(v) {
                let (mut b, mut d, mut e, mut del, mut p) = (None, None, None, None, None);
                for x in split_ws_top(item) {
                    let l = x.to_ascii_lowercase();
                    if is_time(x) { if d.is_none() { d = Some(time(x)) } else { del = Some(time(x)) } } else if is_easing(x) { e = Some(l) } else if l == "allow-discrete" || l == "normal" { b = Some(l) } else if p.is_none() { p = Some(x.to_string()) } else { return None }
                }
                let vals = [b.unwrap_or("normal".into()), d.unwrap_or("0s".into()), e.unwrap_or("ease".into()), del.unwrap_or("0s".into()), p.unwrap_or("all".into())];
                for (c, v) in cols.iter_mut().zip(vals) {
                    c.push(v);
                }
            }
            all(cols.into_iter().map(|c| c.join(", ")).collect())
        }
        "animation" => {
            let mut cols: Vec<Vec<String>> = vec![Vec::new(); 8];
            for item in commas(v) {
                let mut p: [Option<String>; 8] = Default::default();
                for x in split_ws_top(item) {
                    let l = x.to_ascii_lowercase();
                    let k = if is_time(x) {
                        if p[0].is_none() { 0 } else { 2 }
                    } else if is_easing(x) {
                        1
                    } else if l == "infinite" || x.parse::<f32>().is_ok() {
                        3
                    } else if ["normal", "reverse", "alternate", "alternate-reverse"].contains(&l.as_str()) && p[4].is_none() {
                        4
                    } else if ["none", "forwards", "backwards", "both"].contains(&l.as_str()) && p[5].is_none() {
                        5
                    } else if ["running", "paused"].contains(&l.as_str()) {
                        6
                    } else {
                        7
                    };
                    let x = if k == 0 || k == 2 { time(x) } else { x.to_string() };
                    if p[k].replace(x).is_some() {
                        return None;
                    }
                }
                let init = ["0s", "ease", "0s", "1", "normal", "none", "running", "none"];
                for (i, c) in cols.iter_mut().enumerate() {
                    c.push(p[i].take().unwrap_or_else(|| init[i].into()));
                }
            }
            all(cols.into_iter().map(|c| c.join(", ")).collect())
        }
        "grid" | "grid-template" => Some(crate::grid::split_shorthand(name, v).and_then(all).unwrap_or_default()), // E201-M3
        "grid-area" | "grid-row" | "grid-column" => {
            // E201-M3
            let line = |p: &str| crate::grid::line_text(p).map_or_else(|| p.trim().to_string(), |l| l.0);
            let parts: Vec<String> = v.split('/').map(line).collect();
            let n = names.len();
            if parts.len() > n || parts.iter().any(String::is_empty) {
                return None;
            }
            let ident = |p: &String| crate::grid::line_text(p).is_some_and(|l| l.1);
            // A missing value is its start's name, else `auto`.
            let from = [0, 0, 0, 1];
            let mut out = parts.clone();
            while out.len() < n {
                let src = &out[from[out.len()]];
                out.push(if ident(src) { src.clone() } else { "auto".into() });
            }
            all(out)
        }
        "font" => {
            let size_at = t.iter().position(|x| is_length(x) || ["xx-small", "x-small", "small", "medium", "large", "x-large", "xx-large", "xxx-large", "larger", "smaller"].contains(&x.to_ascii_lowercase().split('/').next().unwrap_or("")))?;
            let (mut style, mut caps, mut weight, mut stretch) = (None, None, None, None);
            for x in &t[..size_at] {
                let l = x.to_ascii_lowercase();
                if l == "normal" { continue }
                if l == "italic" || l.starts_with("oblique") { style = Some(l) } else if l == "small-caps" { caps = Some(l) } else if ["bold", "bolder", "lighter"].contains(&l.as_str()) || l.parse::<u16>().is_ok() { weight = Some(l) } else if l.ends_with("condensed") || l.ends_with("expanded") { stretch = Some(l) } else { return None }
            }
            // `12px/20px`, `12px / 20px`, `12px /20px`.
            let rest = t[size_at..].join(" ");
            let (size, lh, family) = match rest.split_once('/') {
                Some((s, a)) => {
                    let a = a.trim_start();
                    let (lh, fam) = a.split_once(' ').unwrap_or((a, ""));
                    (s.trim().to_string(), lh.to_string(), fam.trim().to_string())
                }
                None => {
                    let (s, fam) = rest.split_once(' ').unwrap_or((&rest, ""));
                    (s.to_string(), "normal".to_string(), fam.trim().to_string())
                }
            };
            if family.is_empty() {
                return None;
            }
            let n = || "normal".to_string();
            let mut out = vec![style.unwrap_or_else(n), caps.unwrap_or_else(n)];
            out.extend(FONT_RESETS.iter().map(|(_, v)| v.to_string()));
            out.extend([weight.unwrap_or_else(n), stretch.unwrap_or_else(n), size, lh, family]);
            all(out)
        }
        _ => None,
    }
}


/// What `font` sets, but does not take, with the value it gives them.
const FONT_RESETS: &[(&str, &str)] = &[
    ("font-variant-ligatures", "normal"), ("font-variant-numeric", "normal"), ("font-variant-east-asian", "normal"),
    ("font-variant-alternates", "normal"), ("font-size-adjust", "none"), ("font-language-override", "normal"),
    ("font-kerning", "auto"), ("font-optical-sizing", "auto"), ("font-feature-settings", "normal"),
    ("font-variation-settings", "normal"), ("font-variant-position", "normal"), ("font-variant-emoji", "normal"),
];

/// Shorthand `name` written from its longhands' specified values (`get`), as
/// Chrome writes `el.style`: what is initial is left out.
pub fn specified(name: &str, get: &dyn Fn(&str) -> String) -> Option<String> {
    let skip = |parts: Vec<(String, &[&str])>| {
        let kept: Vec<_> = parts.iter().filter(|(v, initial)| v != "initial" && !initial.contains(&v.as_str())).map(|p| p.0.clone()).collect();
        kept
    };
    let names = longhands(name)?;
    // `inherit` and the like: all of them or no shorthand. A lone `initial`
    // is what a shorthand left out (Chrome keeps them so too).
    let vals: Vec<String> = names.iter().map(|n| get(n)).collect();
    if vals.iter().all(|v| *v == vals[0]) && ["inherit", "initial", "unset", "revert", "revert-layer", "revert-rule"].contains(&vals[0].as_str()) {
        return Some(vals[0].clone());
    }
    if vals.iter().any(|v| ["inherit", "unset", "revert", "revert-layer", "revert-rule"].contains(&v.as_str())) {
        return Some(String::new());
    }
    Some(match name {
        // E214-M1
        n if crate::gap_rules::is(n) => crate::gap_rules::shorthand(n, get, &|parts| {
            let kept: Vec<_> = parts.into_iter().zip(["medium", "none", "currentcolor"]).filter(|(v, i)| v != i).map(|p| p.0).collect();
            if kept.is_empty() { "medium".into() } else { kept.join(" ") }
        }),
        "border-top" | "border-right" | "border-bottom" | "border-left" | "border" => {
            let side = |p: &str| SIDES.map(|side| get(&format!("border-{side}-{p}")));
            if name == "border" && ["width", "style", "color"].iter().any(|p| side(p).iter().any(|x| *x != side(p)[0])) {
                return Some(String::new());
            }
            // E231-M4: it sets the image to none.
            let set = |n: &str, initial: &str| !["", "initial", initial].contains(&&*get(&format!("border-image-{n}")));
            if name == "border" && IMAGE.iter().any(|(n, initial)| set(n, initial)) {
                return Some(String::new());
            }
            let [w, s, c] = ["width", "style", "color"].map(|p| match name {
                "border" => get(&format!("border-top-{p}")),
                _ => get(&format!("{name}-{p}")),
            });
            let kept = skip(vec![(w, &["medium"]), (s, &["none"]), (c, &["currentcolor"])]);
            if kept.is_empty() { "medium".into() } else { kept.join(" ") }
        }
        "border-image" => {
            let [source, slice, width, outset, repeat] = IMAGE.map(|(n, initial)| {
                Some(get(&format!("border-image-{n}"))).filter(|v| v != "initial").unwrap_or_else(|| initial.to_string())
            });
            let mut out = Vec::new();
            out.extend(Some(source).filter(|s| s != "none"));
            out.extend(match (&*slice, &*width, &*outset) {
                ("100%", "1", "0") => None,
                (_, "1", "0") => Some(slice),
                (_, _, "0") => Some(format!("{slice} / {width}")),
                (_, "1", _) => Some(format!("{slice} / / {outset}")),
                _ => Some(format!("{slice} / {width} / {outset}")),
            });
            out.extend(Some(repeat).filter(|r| r != "stretch"));
            if out.is_empty() { "none".into() } else { out.join(" ") }
        }
        // E231-M4: one that is `initial` among others is none of its words.
        "flex" if vals.iter().any(|v| v == "initial") => String::new(),
        "outline" => {
            let kept = skip(vec![(get("outline-color"), &[]), (get("outline-style"), &[]), (get("outline-width"), &[])]);
            if kept.is_empty() { "medium".into() } else { kept.join(" ") }
        }
        "text-decoration" => {
            // E216-M2
            let initial: [&[&str]; 4] = [&["none"], &["auto"], &["solid"], &["currentcolor"]];
            let kept = skip(names.iter().zip(initial).map(|(n, i)| (get(n), i)).collect());
            if kept.is_empty() { "none".into() } else { kept.join(" ") }
        }
        "list-style" => {
            let initial: [&[&str]; 3] = [&["outside"], &["none"], &["disc"]];
            let kept = skip(names.iter().zip(initial).map(|(n, i)| (get(n), i)).collect());
            if kept.is_empty() { "outside".into() } else { kept.join(" ") }
        }
        "flex-flow" => {
            let kept = skip(vec![(get("flex-direction"), &["row"]), (get("flex-wrap"), &["nowrap"])]);
            if kept.is_empty() { "row".into() } else { kept.join(" ") }
        }
        "line-clamp" | "-webkit-line-clamp" => crate::clamp::shorthand(name, get),
        "text-box" => crate::text_box::shorthand(get),
        "text-spacing" => crate::serialize::shorthand(name, get)?,
        "position-try" => crate::anchor::shorthand(&get("position-try-order"), &get("position-try-fallbacks")),
        "columns" => columns(get),
        "border-radius" => {
            let corners: Vec<(String, String)> = names.iter().map(|n| {
                let v = get(n);
                let parts = split_ws_top(&v).into_iter().map(str::to_string).collect::<Vec<_>>();
                (parts.first().cloned().unwrap_or_default(), parts.get(1).or(parts.first()).cloned().unwrap_or_default())
            }).collect();
            let side = |f: fn(&(String, String)) -> String| std::array::from_fn(|i| f(&corners[i]));
            let h = crate::serialize::four(side(|c| c.0.clone()));
            let v = crate::serialize::four(side(|c| c.1.clone()));
            if h == v { h } else { format!("{h} / {v}") }
        }
        "background" => {
            let cols: Vec<Vec<String>> = names.iter().map(|n| commas(&get(n)).into_iter().map(str::to_string).collect()).collect();
            let n = cols[0].len();
            let layers: Vec<_> = (0..n)
                .map(|i| {
                    let at = |k: usize| cols[k].get(i).cloned().unwrap_or_else(|| "initial".into());
                    let set = |k: usize, initial: &[&str]| {
                        let v = at(k);
                        (v != "initial" && !initial.contains(&v.as_str())).then_some(v)
                    };
                    let mut out = Vec::new();
                    out.extend(set(0, &["none"]));
                    let size = set(3, &["auto"]);
                    let pos = [set(1, &["0%"]), set(2, &["0%"])];
                    if pos.iter().any(Option::is_some) || size.is_some() {
                        out.push(format!("{} {}", at(1).replace("initial", "0%"), at(2).replace("initial", "0%")));
                    }
                    if let Some(s) = size {
                        out.push(format!("/ {s}"));
                    }
                    out.extend(set(4, &["repeat"]));
                    out.extend(set(5, &["scroll"]));
                    let (o, c) = (set(6, &["padding-box"]), set(7, &["border-box"]));
                    match (o, c) {
                        (Some(o), Some(c)) if o == c => out.push(o),
                        (o, c) => {
                            out.extend(o);
                            out.extend(c);
                        }
                    }
                    let color = get("background-color");
                    if i + 1 == n && !["initial", "transparent", "rgba(0, 0, 0, 0)"].contains(&color.as_str()) {
                        out.push(color);
                    }
                    if out.is_empty() { "none".to_string() } else { out.join(" ") }
                })
                .collect();
            layers.join(", ")
        }
        "transition" => {
            let cols: Vec<Vec<String>> = names.iter().map(|n| commas(&get(n)).into_iter().map(str::to_string).collect()).collect();
            (0..cols[4].len())
                .map(|i| {
                    let at = |k: usize| cols[k].get(i).cloned().unwrap_or_default();
                    let mut v = Vec::new();
                    let (duration, delay) = (!zero_time(&at(1)), !zero_time(&at(3)));
                    if at(4) != "all" || !duration && !delay {
                        v.push(at(4));
                    }
                    if duration || delay {
                        v.push(at(1));
                    }
                    if at(2) != "ease" {
                        v.push(at(2));
                    }
                    if delay {
                        v.push(at(3));
                    }
                    if at(0) != "normal" {
                        v.push(at(0));
                    }
                    v.join(" ")
                })
                .collect::<Vec<_>>()
                .join(", ")
        }
        "background-position" => format!("{} {}", get("background-position-x"), get("background-position-y")),
        "animation" => {
            let cols: Vec<Vec<String>> = names.iter().map(|n| commas(&get(n)).into_iter().map(str::to_string).collect()).collect();
            (0..cols[7].len())
                .map(|i| cols.iter().map(|c| c.get(i).cloned().unwrap_or_default()).collect::<Vec<_>>().join(" "))
                .collect::<Vec<_>>()
                .join(", ")
        }
        "font" => {
            if FONT_RESETS.iter().any(|(n, v)| get(n) != *v) {
                return Some(String::new());
            }
            let mut v: Vec<String> = ["font-style", "font-variant-caps", "font-weight", "font-stretch"].map(get).into_iter().filter(|x| x != "normal").collect();
            let lh = get("line-height");
            v.push(if lh == "normal" { get("font-size") } else { format!("{} / {lh}", get("font-size")) });
            v.push(get("font-family"));
            v.join(" ")
        }
        "grid" | "grid-template" => crate::grid::join_shorthand(name, &vals),
        "grid-area" | "grid-row" | "grid-column" => {
            let mut p: Vec<String> = names.iter().map(|n| get(n)).collect();
            let ident = |v: &str| crate::grid::line_text(v).is_some_and(|l| l.1);
            // The last value goes when it is what leaving it out would give.
            let from = [0, 0, 0, 1];
            while p.len() > 1 {
                let src = &p[from[p.len() - 1]];
                let implied = if ident(src) { src.clone() } else { "auto".into() };
                if p[p.len() - 1] != implied {
                    break;
                }
                p.pop();
            }
            p.join(" / ")
        }
        _ => return crate::serialize::shorthand(name, get),
    })
}

#[cfg(test)]
mod tests {
    /// A shorthand split into its longhands and written back, as Chrome does.
    #[test]
    fn shorthands_round_trip_as_chrome() {
        let cases = [
            ("background", "url(a.png) no-repeat 10px 20px/cover, blue", "url(\"a.png\") 10px 20px / cover no-repeat, blue"),
            ("transition", "all 0.3s cubic-bezier(0.4, 0, 0.2, 1)", "0.3s cubic-bezier(0.4, 0, 0.2, 1)"),
            ("font", "600 14px/1.5 a, serif", "600 14px / 1.5 a, serif"),
            ("border", "0 #fff", "0px rgb(255, 255, 255)"),
            ("flex", "1", "1 1 0%"),
            ("grid-area", "1 / 2", "1 / 2"),
            ("border-radius", "1px 2px / 3px", "1px 2px / 3px"),
            ("margin", "inherit", "inherit"),
        ];
        for (name, value, want) in cases {
            let longhands = super::expand(name, value).unwrap_or_else(|| panic!("{name}: {value}"));
            let get = |l: &str| longhands.iter().find(|(n, _)| *n == l).map(|(_, v)| v.clone()).unwrap_or_default();
            assert_eq!(super::specified(name, &get).as_deref(), Some(want), "{name}: {value}");
        }
    }
}
