//! E113-M1: value grammars checked before the cascade probe of
//! `declaration_valid`. The probe asks whether a value changes the computed
//! style, so a value of the right shape that the engine does not model (an
//! `auto` it ignores, a modifier it never reads) looks valid; these tell.

use starfish_css::split_ws_top;

/// Whether `value` is in `prop`'s grammar; `None` when it is not checked
/// here (a `url()` with bad modifiers is invalid anywhere).
pub(crate) fn check(prop: &str, value: &str) -> Option<bool> {
    if !urls_valid(value) {
        return Some(false);
    }
    // E227-M1: a length stands for each of the functions.
    if let Some(valid) = crate::anchor::valid(prop, value) {
        return Some(valid);
    }
    if starfish_css::has_anchor(value) {
        let plain = starfish_css::replace_anchors(value, &mut |f| crate::anchor::takes(prop, f).then(|| "1px".into()));
        return Some(plain.is_some_and(|v| check(prop, &v) != Some(false)));
    }
    let lower = value.to_ascii_lowercase();
    let w: Vec<&str> = split_ws_top(&lower);
    // A math function `math_types` cannot read (`sign()` inside): not judged here.
    let math = w.iter().filter(|t| ["calc(", "min(", "max(", "clamp("].iter().any(|f| t.starts_with(f))).count();
    if math > starfish_css::math_types(&lower).map_or(0, |ts| ts.len()) {
        return None;
    }
    // E201-M3
    if prop.starts_with("grid-") {
        if let Some(valid) = crate::grid::valid(prop, value) {
            return Some(valid);
        }
    }
    // E216-M2
    if let Some(v) = crate::text_lines::specified(prop, value) {
        return Some(v.is_some());
    }
    // E236-M3
    if let Some(v) = crate::properties::specified_list(prop, value) {
        return Some(v.is_some());
    }
    let shape = match prop {
        "list-style" if crate::shorthands::expand(prop, value).is_none() => Some(false),
        // (One it can read may still be none: the probe tells.)
        "text-decoration" if crate::shorthands::expand(prop, value).is_none() => Some(false),
        "align-items" => Some(items(&w, false)),
        "justify-items" => Some(items(&w, true)),
        "align-self" => Some(self_align(&w, false)),
        "justify-self" => Some(self_align(&w, true)),
        "align-content" => Some(content(&w, false)),
        "justify-content" => Some(content(&w, true)),
        // E200-M2
        "place-content" | "place-items" | "place-self" => {
            let parts = crate::shorthands::expand(prop, &lower);
            Some(parts.is_some_and(|p| !p.is_empty() && p.iter().all(|(n, v)| check(n, v) != Some(false))))
        }
        "box-shadow" => Some(lower.trim() == "none" || top_commas(value).iter().all(|s| shadow(s))),
        // A bare string is not an `<image>` (only `url("…")` is).
        "background-image" | "list-style-image" | "border-image-source" | "mask-image" => {
            // E215-M7
            let string = w.iter().any(|t| t.starts_with(['"', '\'']));
            (string || crate::images::specified(value).is_none()).then_some(false)
        }
        "background" | "border-image" | "list-style" | "mask" | "shape-outside" | "content"
            if crate::images::specified(value).is_none() =>
        {
            Some(false)
        }
        // E215-M8
        "image-orientation" => Some(matches!(w[..], ["none" | "from-image"])),
        "image-rendering" => {
            Some(matches!(w[..], ["auto" | "smooth" | "high-quality" | "crisp-edges" | "pixelated"]))
        }
        "object-position" => Some(position(&w)),
        // E204-M2
        "container-name" => Some(container_names(value)),
        // E234-M3
        "view-transition-name" => Some(matches!(w[..], [n] if name(n))),
        "view-transition-group" => Some(matches!(w[..], [n] if name(n))),
        "view-transition-class" => Some(w == ["none"] || !w.is_empty() && w.iter().all(|n| name(n) && *n != "none")),
        "container" => Some(match value.split_once('/') {
            Some((names, kind)) => container_names(names) && check("container-type", kind) == Some(true),
            None => container_names(value),
        }),
        // CSS Box Alignment 3 §8: `normal | <length-percentage [0,∞]>`.
        "row-gap" | "column-gap" | "grid-row-gap" | "grid-column-gap" => Some(matches!(w.as_slice(), [g] if gap(g))),
        // E237-M1
        "tab-size" if math == 0 => {
            Some(matches!(w[..], [t] if length(t, true, false) == Some(true) || t.parse::<f32>().is_ok_and(|n| n >= 0.0)))
        }
        "tab-size" if value.contains('%') => Some(false),
        // E214-M4
        "column-height" | "column-width" => {
            Some(matches!(w[..], [h] if h == "auto" || length(h, true, false) == Some(true)))
        }
        "column-count" if math == 0 => {
            Some(matches!(w[..], [n] if n == "auto" || n.parse::<u32>().is_ok_and(|n| n > 0)))
        }
        "column-fill" => Some(matches!(w[..], ["auto" | "balance" | "balance-all"])),
        "column-span" => Some(matches!(w[..], ["none" | "all"])),
        "columns" if math == 0 => Some(crate::shorthands::expand("columns", value).is_some()),
        "column-wrap" => Some(matches!(w[..], ["auto" | "nowrap" | "wrap"])),
        // E214-M1
        n if crate::gap_rules::is(n) => Some(match crate::shorthands::longhands(n) {
            Some(_) => crate::gap_rules::expand(n, value)
                .is_some_and(|p| p.iter().all(|(n, v)| check(n, v) == Some(true))),
            None => crate::gap_rules::valid(n, &lower, |part, t| match part {
                "width" => border_width(t),
                "style" => border_style(t),
                "color" => color(t),
                _ => length_pct(t),
            }),
        }),
        "gap" | "grid-gap" => Some(matches!(w.as_slice(), [a] if gap(a)) || matches!(w.as_slice(), [a, b] if gap(a) && gap(b))),
        "color-scheme" => Some(color_scheme(&w)),
        // E156-M6: `auto` alone, or names, of which these are none.
        "will-change" => Some(
            lower.trim() == "auto"
                || list(&lower, |w| matches!(w, [n] if !["auto", "all", "none", "will-change"].contains(n) && !n.starts_with(|c: char| c.is_ascii_digit()))),
        ),
        "white-space-collapse" => Some(matches!(w.as_slice(), ["collapse" | "discard" | "preserve" | "preserve-breaks" | "preserve-spaces" | "break-spaces"])),
        "text-wrap" => Some(text_wrap(&w)),
        "mask-composite" => Some(list(&lower, |w| matches!(w, ["add" | "subtract" | "intersect" | "exclude"]))),
        "animation-duration" => Some(list(&lower, |w| matches!(w, ["auto"]) || matches!(w, [t] if time(t, true)))),
        "transition-duration" => Some(list(&lower, |w| matches!(w, [t] if time(t, true)))),
        "animation-delay" | "transition-delay" => Some(list(&lower, |w| matches!(w, [t] if time(t, false)))),
        "animation-iteration-count" => Some(list(&lower, |w| matches!(w, ["infinite"]) || matches!(w, [n] if number(n)))),
        // E139-M6
        "animation-timing-function" | "transition-timing-function" => {
            Some(list(&lower, |w| matches!(w, [t] if easing(t))))
        }
        "animation-direction" => Some(list(&lower, |w| matches!(w, [k] if DIRECTIONS.contains(k)))),
        "animation-fill-mode" => Some(list(&lower, |w| matches!(w, [k] if FILLS.contains(k)))),
        "animation-play-state" => Some(list(&lower, |w| matches!(w, ["running" | "paused"]))),
        "animation-composition" => {
            Some(list(&lower, |w| matches!(w, ["replace" | "add" | "accumulate"])))
        }
        "transition-behavior" => Some(list(&lower, |w| matches!(w, ["normal" | "allow-discrete"]))),
        // An escape or a string may have a space in it.
        "animation-name" | "animation" if value.contains(['\\', '"', '\'']) => None,
        "animation-name" => Some(list(&lower, |w| matches!(w, [n] if animation_name(n)))),
        "transition-property" => {
            let one = |w: &[&str]| matches!(w, [n] if *n != "none" && ident(n));
            Some(lower.trim() == "none" || list(&lower, one))
        }
        "transition" => {
            let one = top_commas(&lower).len() == 1;
            Some(list(&lower, |w| {
                let name = |t: &str| ident(t) && (one || t != "none");
                let any = |t: &str| time(t, false);
                first_time(w) && each_once(w, &[&any, &any, &easing, &behavior, &name])
            }))
        }
        "animation" => Some(list(&lower, |w| {
            let count = |t: &str| t == "infinite" || number(t);
            let state = |t: &str| matches!(t, "running" | "paused");
            let kinds: [&dyn Fn(&str) -> bool; 8] = [
                &|t| t == "auto" || time(t, false), &|t| time(t, false), &easing, &count,
                &|t| DIRECTIONS.contains(&t), &|t| FILLS.contains(&t), &state, &animation_name,
            ];
            first_time(w) && each_once(w, &kinds)
        })),
        "text-shadow" => Some(lower.trim() == "none" || top_commas(value).iter().all(|s| text_shadow(s))),
        "flex" => Some(flex(&w)),
        "transform-origin" => Some(transform_origin(&w)),
        // E116-M3: an outline has no `hidden` style.
        "outline-style" | "outline" => (w.contains(&"hidden")).then_some(false),
        "font-kerning" => Some(matches!(w.as_slice(), ["auto" | "normal" | "none"])), // E149-M4
        _ => box_property(prop, &w),
    };
    shape
}

/// E122-M1: the box properties, physical and logical: sizes, paddings,
/// margins, insets, borders; a shorthand of the four sides takes 1–4
/// values, one of two (`-block`, `-inline`) 1–2.
fn box_property(prop: &str, w: &[&str]) -> Option<bool> {
    // Another function (`anchor()`, `round()`, `compute()`…) is left to the probe.
    if w.iter().any(|t| other_function(t) && starfish_css::parse_color(t).is_none()) {
        return None;
    }
    let arity = |n: usize| (1..=n).contains(&w.len());
    let all = |f: fn(&str) -> bool| w.iter().all(|t| f(t));
    let (sides, item): (usize, fn(&str) -> bool) = match prop {
        "width" | "height" | "inline-size" | "block-size" | "min-width" | "min-height"
        | "min-inline-size" | "min-block-size" => (1, |t| t == "auto" || size(t)),
        "max-width" | "max-height" | "max-inline-size" | "max-block-size" => {
            (1, |t| t == "none" || size(t))
        }
        "padding" => (4, nonneg_lp),
        "padding-block" | "padding-inline" => (2, nonneg_lp),
        "margin" | "inset" => (4, offset),
        "margin-block" | "margin-inline" | "inset-block" | "inset-inline" => (2, offset),
        // E226-M1
        "scroll-margin" => (4, |t| length(t, false, false) == Some(true)),
        "scroll-margin-block" | "scroll-margin-inline" => (2, |t| length(t, false, false) == Some(true)),
        "scroll-padding" => (4, |t| t == "auto" || nonneg_lp(t)),
        "scroll-padding-block" | "scroll-padding-inline" => (2, |t| t == "auto" || nonneg_lp(t)),
        _ if prop.starts_with("scroll-margin-") => (1, |t| length(t, false, false) == Some(true)),
        _ if prop.starts_with("scroll-padding-") => (1, |t| t == "auto" || nonneg_lp(t)),
        "border-width" => (4, border_width),
        "border-block-width" | "border-inline-width" => (2, border_width),
        "border-style" => (4, border_style),
        "border-block-style" | "border-inline-style" => (2, border_style),
        "border-color" => (4, color),
        "border-block-color" | "border-inline-color" => (2, color),
        "border-image-outset" => (4, |t| number(t) || length(t, true, false) == Some(true)),
        "border-image-width" => (4, |t| t == "auto" || number(t) || nonneg_lp(t)),
        "border"
        | "border-top"
        | "border-right"
        | "border-bottom"
        | "border-left"
        | "border-block"
        | "border-inline"
        | "border-block-start"
        | "border-block-end"
        | "border-inline-start"
        | "border-inline-end" => return Some(border_line(w)),
        "background-attachment" => {
            return Some(
                w.iter()
                    .all(|t| matches!(t.trim_end_matches(','), "scroll" | "fixed" | "local")),
            )
        }
        "background-origin" => {
            return Some(w.iter().all(|t| {
                matches!(
                    t.trim_end_matches(','),
                    "border-box" | "padding-box" | "content-box"
                )
            }))
        }
        p => {
            let side = |s: &str| {
                [
                    "top",
                    "right",
                    "bottom",
                    "left",
                    "block-start",
                    "block-end",
                    "inline-start",
                    "inline-end",
                ]
                .iter()
                .any(|d| s == *d)
            };
            let longhand = |pre: &str, post: &str| {
                p.strip_prefix(pre)
                    .and_then(|s| s.strip_suffix(post))
                    .is_some_and(side)
            };
            if longhand("padding-", "") {
                (1, nonneg_lp)
            } else if longhand("margin-", "")
                || longhand("inset-", "")
                || side(p) && !p.contains('-')
            {
                (1, offset)
            } else if longhand("border-", "-width") {
                (1, border_width)
            } else if longhand("border-", "-style") {
                (1, border_style)
            } else if longhand("border-", "-color") {
                (1, color)
            } else {
                return None;
            }
        }
    };
    Some(arity(sides) && all(item))
}

/// A function other than a math one.
fn other_function(t: &str) -> bool {
    t.contains('(')
        && !["calc(", "min(", "max(", "clamp("]
            .iter()
            .any(|f| t.starts_with(f))
}
fn nonneg_lp(t: &str) -> bool {
    length(t, true, true) == Some(true)
}
fn size(t: &str) -> bool {
    let keyword = matches!(
        t,
        "min-content"
            | "max-content"
            | "fit-content"
            | "stretch"
            | "-webkit-fill-available"
            | "-moz-available"
            | "-webkit-min-content"
            | "-webkit-max-content"
            | "-webkit-fit-content"
            | "-moz-fit-content"
            | "-moz-min-content"
            | "-moz-max-content"
            | "intrinsic"
            | "min-intrinsic"
    );
    keyword || nonneg_lp(t)
}
fn offset(t: &str) -> bool {
    t == "auto" || length_pct(t)
}
fn border_width(t: &str) -> bool {
    matches!(t, "thin" | "medium" | "thick") || length(t, true, false) == Some(true)
}
fn border_style(t: &str) -> bool {
    matches!(
        t,
        "none"
            | "hidden"
            | "dotted"
            | "dashed"
            | "solid"
            | "double"
            | "groove"
            | "ridge"
            | "inset"
            | "outset"
    )
}
pub(crate) fn color(t: &str) -> bool {
    // (`currentcolor` can be in a function; any colour does for it here.)
    starfish_css::parse_color(&t.replace("currentcolor", "black")).is_some()
}
/// `<line-width> || <line-style> || <color>`.
fn border_line(w: &[&str]) -> bool {
    let (mut wd, mut st, mut co) = (false, false, false);
    for t in w {
        let slot = if !wd && border_width(t) {
            &mut wd
        } else if !st && border_style(t) {
            &mut st
        } else if !co && color(t) {
            &mut co
        } else {
            return false;
        };
        *slot = true;
    }
    !w.is_empty()
}

/// A comma list whose every item (as words) passes `item`.
fn list(lower: &str, item: impl Fn(&[&str]) -> bool) -> bool {
    top_commas(lower).iter().all(|s| item(&split_ws_top(s)))
}

const DIRECTIONS: &[&str] = &["normal", "reverse", "alternate", "alternate-reverse"];
const FILLS: &[&str] = &["none", "forwards", "backwards", "both"];

fn behavior(t: &str) -> bool {
    matches!(t, "normal" | "allow-discrete")
}

/// E139-M6: a `<custom-ident>`, no CSS-wide keyword.
fn ident(t: &str) -> bool {
    let bare = t.trim_start_matches('-');
    let part = |c: char| c.is_alphanumeric() || matches!(c, '-' | '_' | '\\') || !c.is_ascii();
    (t.starts_with("--") || !bare.starts_with(|c: char| c.is_ascii_digit()) && !bare.is_empty())
        && t.chars().all(part)
        && !matches!(t, "inherit" | "initial" | "unset" | "revert" | "revert-layer" | "revert-rule" | "default")
}

/// The same, with escapes of any character in it (E234-M3).
fn name(t: &str) -> bool {
    ident(t) || starfish_css::container::container_name(t).is_some()
}

fn animation_name(t: &str) -> bool {
    t.starts_with(['"', '\'']) || ident(t)
}

/// An `<easing-function>` (CSS Easing 1 §2).
fn easing(t: &str) -> bool {
    const KEYWORDS: &[&str] =
        &["linear", "ease", "ease-in", "ease-out", "ease-in-out", "step-start", "step-end"];
    let Some((name, args)) = t.strip_suffix(')').and_then(|t| t.split_once('(')) else {
        return KEYWORDS.contains(&t);
    };
    if args.contains('(') {
        // With a math function.
        return !args.split(',').any(|a| a.trim().starts_with('('));
    }
    let args: Vec<&str> = args.split(',').map(str::trim).collect();
    match (name, args.as_slice()) {
        ("cubic-bezier", [x1, y1, x2, y2]) => {
            let n = |t: &str| t.parse::<f32>().ok();
            let x = |t: &str| n(t).is_some_and(|x| (0.0..=1.0).contains(&x));
            x(x1) && x(x2) && n(y1).is_some() && n(y2).is_some()
        }
        ("steps", [n, jump @ ..]) => {
            let least = if matches!(jump, ["jump-none"]) { 2 } else { 1 };
            let jumps = ["start", "end", "jump-start", "jump-end", "jump-both", "jump-none"];
            n.parse::<u32>().is_ok_and(|n| n >= least)
                && (jump.is_empty() || matches!(jump, [j] if jumps.contains(j)))
        }
        ("linear", _) => crate::parse_easing(t).is_some(),
        _ => false,
    }
}

/// The first time of a shorthand is the duration, not below 0.
fn first_time(w: &[&str]) -> bool {
    w.iter().find(|t| time(t, false)).is_none_or(|t| time(t, true))
}

/// Whether each of `w` is another one of these `kinds`, taken in their order.
fn each_once(w: &[&str], kinds: &[&dyn Fn(&str) -> bool]) -> bool {
    let mut left: Vec<_> = kinds.iter().collect();
    !w.is_empty()
        && w.iter().all(|t| match left.iter().position(|k| k(t)) {
            Some(i) => {
                left.remove(i);
                true
            }
            None => false,
        })
}

/// `<time>`, a literal or a math function of times; `nonneg`: `[0,∞]`.
fn time(t: &str, nonneg: bool) -> bool {
    if ["calc(", "min(", "max(", "clamp("].iter().any(|f| t.starts_with(f)) {
        return starfish_css::math_types(t).is_some_and(|ts| ts.iter().all(|&(ty, p)| ty == "time" && !p));
    }
    let num = t.strip_suffix("ms").or_else(|| t.strip_suffix('s'));
    num.and_then(|n| n.parse::<f32>().ok()).is_some_and(|n| !(nonneg && n < 0.0))
}

/// `<number [0,∞]>`, a literal or a math function of numbers.
fn number(t: &str) -> bool {
    if ["calc(", "min(", "max(", "clamp("].iter().any(|f| t.starts_with(f)) {
        return starfish_css::math_types(t).is_some_and(|ts| ts.iter().all(|&(ty, p)| ty == "number" && !p));
    }
    t.parse::<f32>().is_ok_and(|n| n >= 0.0)
}

fn gap(t: &str) -> bool {
    t == "normal" || length(t, true, true) == Some(true)
}

const CSS_WIDE: &[&str] = &["inherit", "initial", "unset", "revert", "revert-layer", "revert-rule", "default"];

/// CSS Color Adjust 1 §2.1: `normal | [light | dark | <custom-ident>]+ && only?`.
pub(crate) fn color_scheme(w: &[&str]) -> bool {
    if w == ["normal"] {
        return true;
    }
    let names = match w {
        ["only", rest @ ..] => rest,
        [rest @ .., "only"] => rest,
        _ => w,
    };
    !names.is_empty()
        && names.iter().all(|n| {
            n.starts_with(|c: char| c.is_ascii_alphabetic() || c == '-' || c == '_')
                && !n.contains(',')
                && !matches!(*n, "normal" | "only")
                && !CSS_WIDE.contains(n)
        })
}

/// CSS Text 4 §5.1: `<'text-wrap-mode'> || <'text-wrap-style'>`.
fn text_wrap(w: &[&str]) -> bool {
    let mode = |t: &str| matches!(t, "wrap" | "nowrap");
    let style = |t: &str| matches!(t, "auto" | "balance" | "stable" | "pretty" | "avoid-orphans");
    match w {
        [a] => mode(a) || style(a),
        [a, b] => mode(a) && style(b) || style(a) && mode(b),
        _ => false,
    }
}

/// `[<color>? && <length>{2,3}]` with a non-negative blur.
fn text_shadow(s: &str) -> bool {
    let (mut color, mut lengths, mut run_over) = (false, 0, false);
    for t in split_ws_top(s) {
        if let Some(ok) = length(t, lengths == 2, false) {
            if !ok || run_over {
                return false;
            }
            lengths += 1;
            continue;
        }
        if color || starfish_css::parse_color(t).is_none() && !t.eq_ignore_ascii_case("currentcolor") {
            return false;
        }
        color = true;
        run_over |= lengths > 0;
    }
    (2..=3).contains(&lengths)
}

/// CSS Flexbox 1 §7.1: `none | [<'flex-grow'> <'flex-shrink'>? || <'flex-basis'>]`.
fn flex(w: &[&str]) -> bool {
    w == ["none"] || flex_parts(w).is_some()
}

/// The factors and the basis of a `flex` value other than `none`. A unitless
/// zero is a factor unless two factors came before it.
pub(crate) fn flex_parts<'a>(w: &[&'a str]) -> Option<(Vec<&'a str>, Option<&'a str>)> {
    let (mut factors, mut basis, mut factors_over) = (Vec::new(), None, false);
    for &t in w {
        let lt = t.to_ascii_lowercase();
        if number(&lt) && !(lt == "0" && factors.len() == 2) {
            if factors.len() == 2 || factors_over {
                return None;
            }
            factors.push(t);
            continue;
        }
        let keyword = matches!(lt.as_str(), "auto" | "content" | "min-content" | "max-content" | "fit-content" | "stretch" | "-webkit-fill-available");
        if basis.is_some() || !(keyword || length(&lt, true, true) == Some(true)) {
            return None;
        }
        basis = Some(t);
        factors_over = !factors.is_empty();
    }
    (!factors.is_empty() || basis.is_some()).then_some((factors, basis))
}

fn length_pct(t: &str) -> bool {
    length(t, false, true) == Some(true)
}
fn x_keyword(t: &str) -> bool {
    matches!(t, "left" | "center" | "right")
}
fn y_keyword(t: &str) -> bool {
    matches!(t, "top" | "center" | "bottom")
}

/// One or two words of a `<position>` (or `transform-origin`): a keyword or
/// a length-percentage; x then y, or two keywords in either order.
fn position_short(w: &[&str]) -> bool {
    match w {
        [a] => x_keyword(a) || y_keyword(a) || length_pct(a),
        [a, b] => (x_keyword(a) || length_pct(a)) && (y_keyword(b) || length_pct(b)) || x_keyword(a) && y_keyword(b) || y_keyword(a) && x_keyword(b),
        _ => false,
    }
}

/// CSS Transforms 1 §7: a short position, then an optional z `<length>`.
fn transform_origin(w: &[&str]) -> bool {
    match w {
        [xy @ .., z] if w.len() == 3 => position_short(xy) && length(z, false, false) == Some(true),
        _ => position_short(w),
    }
}

/// CSS Values 4 §8.3 `<position>`: the short forms, or `edge offset` twice.
pub(crate) fn position(w: &[&str]) -> bool {
    let edge_x = |t: &str| matches!(t, "left" | "right");
    let edge_y = |t: &str| matches!(t, "top" | "bottom");
    match w {
        [a, b, c, d] => length_pct(b) && length_pct(d) && (edge_x(a) && edge_y(c) || edge_y(a) && edge_x(c)),
        _ => position_short(w),
    }
}

/// E149-M4: a `<position>` with what is across first (CSS Values 4 §8.3.2).
pub(crate) fn position_order(value: &str) -> String {
    let w = split_ws_top(value);
    let is = |t: &str, of: [&str; 2]| of.iter().any(|k| t.eq_ignore_ascii_case(k));
    let (a, b) = w.split_at(w.len() / 2);
    let swap = !a.is_empty() && (is(a[0], ["top", "bottom"]) || is(b[0], ["left", "right"]));
    if swap { [b, a].concat() } else { w }.join(" ")
}

/// E149-M4: `value`, valid for `prop`, with its `<position>`s and images as CSSOM writes them.
pub fn images_text(prop: &str, value: &str) -> String {
    if prop == "object-position" {
        return match split_ws_top(value)[..] {
            [y] if y_keyword(&y.to_ascii_lowercase()) && !y.eq_ignore_ascii_case("center") => {
                format!("center {y}")
            }
            [x] => format!("{x} center"),
            _ => position_order(value),
        };
    }
    crate::images::specified(value).unwrap_or_else(|| value.to_string()) // E215-M7
}

// --- CSS Box Alignment 3 §4–6 ---

const SELF_POSITION: &[&str] = &["center", "start", "end", "self-start", "self-end", "flex-start", "flex-end", "anchor-center"];
const CONTENT_POSITION: &[&str] = &["center", "start", "end", "flex-start", "flex-end"];
const DISTRIBUTION: &[&str] = &["space-between", "space-around", "space-evenly", "stretch"];

fn baseline(w: &[&str]) -> bool {
    matches!(w, ["baseline"] | ["first" | "last", "baseline"])
}

/// `<overflow-position>? <position>` (`left` / `right` too when `justify`).
fn positional(w: &[&str], positions: &[&str], justify: bool) -> bool {
    let w = match w {
        ["safe" | "unsafe", rest @ ..] => rest,
        _ => w,
    };
    matches!(w, [p] if positions.contains(p) || justify && matches!(*p, "left" | "right"))
}

fn items(w: &[&str], justify: bool) -> bool {
    let legacy = matches!(w, ["legacy"] | ["legacy", "left" | "right" | "center"] | ["left" | "right" | "center", "legacy"]);
    matches!(w, ["normal" | "stretch"]) || baseline(w) || positional(w, SELF_POSITION, justify) || justify && legacy
}

fn self_align(w: &[&str], justify: bool) -> bool {
    matches!(w, ["auto" | "normal" | "stretch"]) || baseline(w) || positional(w, SELF_POSITION, justify)
}

fn content(w: &[&str], justify: bool) -> bool {
    matches!(w, ["normal"])
        || !justify && baseline(w)
        || matches!(w, [d] if DISTRIBUTION.contains(d))
        || positional(w, CONTENT_POSITION, justify)
}

// --- box-shadow (CSS Backgrounds 3 §7.1) ---

/// The parts of `s` between top-level commas.
fn top_commas(s: &str) -> Vec<&str> {
    let (mut out, mut depth, mut from) = (Vec::new(), 0i32, 0);
    for (i, c) in s.char_indices() {
        match c {
            '(' => depth += 1,
            ')' => depth -= 1,
            ',' if depth == 0 => {
                out.push(&s[from..i]);
                from = i + 1;
            }
            _ => {}
        }
    }
    out.push(&s[from..]);
    out
}

/// `<color>? && [<length>{2} <length [0,∞]>? <length>?] && inset?`: the
/// lengths in one run, the color and `inset` once each, before or after it.
fn shadow(s: &str) -> bool {
    let (mut color, mut inset, mut lengths, mut run_over) = (false, false, 0, false);
    for t in split_ws_top(s) {
        if t.eq_ignore_ascii_case("inset") {
            if inset {
                return false;
            }
            inset = true;
        } else if let Some(ok) = length(t, lengths == 2, false) {
            if !ok || run_over {
                return false;
            }
            lengths += 1;
            continue;
        } else if color || starfish_css::parse_color(t).is_none() && !t.eq_ignore_ascii_case("currentcolor") {
            return false;
        } else {
            color = true;
        }
        run_over |= lengths > 0;
    }
    (2..=4).contains(&lengths)
}

const LENGTH_UNITS: &[&str] = &[
    "px", "em", "rem", "ex", "rex", "ch", "rch", "cap", "rcap", "ic", "ric", "lh", "rlh", "vw", "vh", "vi", "vb",
    "vmin", "vmax", "svw", "svh", "lvw", "lvh", "dvw", "dvh", "cqw", "cqh", "cqi", "cqb", "cqmin", "cqmax", "cm",
    "mm", "q", "in", "pt", "pc",
];

/// `Some(valid)` for a token shaped like a length (a number, a dimension or
/// a math function); `None` for anything else. `nonneg`: a literal may not
/// be negative; `pct`: a percentage is allowed.
pub(crate) fn length(t: &str, nonneg: bool, pct: bool) -> Option<bool> {
    let lt = t.to_ascii_lowercase();
    if ["calc(", "min(", "max(", "clamp("].iter().any(|f| lt.starts_with(f)) {
        let types = starfish_css::math_types(t);
        return Some(types.is_some_and(|ts| ts.iter().all(|&(ty, p)| (ty == "length" || pct && ty == "percent") && (pct || !p))));
    }
    let digits = lt.trim_start_matches(['+', '-']);
    if !digits.starts_with(|c: char| c.is_ascii_digit() || c == '.') {
        return None;
    }
    let split = digits.find(|c: char| !(c.is_ascii_digit() || c == '.')).unwrap_or(digits.len());
    let (num, unit) = digits.split_at(split);
    let Ok(n) = num.parse::<f32>() else { return Some(false) };
    let negative = lt.starts_with('-') && n != 0.0;
    let unit_ok = unit.is_empty() && n == 0.0 || LENGTH_UNITS.contains(&unit) || pct && unit == "%";
    Some(unit_ok && !(nonneg && negative))
}

// --- <url-modifier> (CSS Values 5 §4.5) ---

const REFERRER_POLICIES: &[&str] = &[
    "no-referrer", "no-referrer-when-downgrade", "same-origin", "origin", "strict-origin",
    "origin-when-cross-origin", "strict-origin-when-cross-origin", "unsafe-url",
];

/// E204-M2: `none` or names.
fn container_names(value: &str) -> bool {
    let mut names = value.split_ascii_whitespace().peekable();
    let none = value.trim().eq_ignore_ascii_case("none");
    none || names.peek().is_some() && names.all(|n| starfish_css::container::container_name(n).is_some())
}

/// Every `url(…)` in `value`: a quoted URL, then modifiers, each named once:
/// `cross-origin(anonymous | use-credentials)`, `integrity(<string>)`,
/// `referrer-policy(<policy>)`, or another ident / function (ignored). An
/// unquoted URL takes none.
fn urls_valid(value: &str) -> bool {
    let lower = value.to_ascii_lowercase();
    let mut at = 0;
    while let Some(i) = lower[at..].find("url(").map(|i| i + at) {
        let start = i + 4;
        let mut depth = 1;
        let mut quote = None;
        let mut end = None;
        for (j, c) in value[start..].char_indices() {
            match (quote, c) {
                (Some(q), _) if c == q => quote = None,
                (Some(_), _) => {}
                (None, '"' | '\'') => quote = Some(c),
                (None, '(') => depth += 1,
                (None, ')') => {
                    depth -= 1;
                    if depth == 0 {
                        end = Some(start + j);
                        break;
                    }
                }
                _ => {}
            }
        }
        let Some(end) = end else { return true }; // unclosed: the parser's call
        if !url_args_valid(&value[start..end]) {
            return false;
        }
        at = end;
    }
    true
}

fn url_args_valid(args: &str) -> bool {
    let words = split_ws_top(args.trim());
    let Some((url, modifiers)) = words.split_first() else { return true };
    let quoted = |s: &str| s.len() >= 2 && (s.starts_with('"') && s.ends_with('"') || s.starts_with('\'') && s.ends_with('\''));
    if !quoted(url) {
        return modifiers.is_empty();
    }
    let mut seen: Vec<String> = Vec::new();
    for m in modifiers {
        let (name, inner) = match m.find('(') {
            Some(p) if m.ends_with(')') => (m[..p].to_ascii_lowercase(), Some(m[p + 1..m.len() - 1].trim())),
            Some(_) => return false,
            None => (m.to_ascii_lowercase(), None),
        };
        if !name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '-' || c == '_') || seen.contains(&name) {
            return false;
        }
        let ok = match (name.as_str(), inner) {
            ("cross-origin", Some(a)) => matches!(a.to_ascii_lowercase().as_str(), "anonymous" | "use-credentials"),
            ("integrity", Some(a)) => quoted(a),
            ("referrer-policy", Some(a)) => REFERRER_POLICIES.contains(&a.to_ascii_lowercase().as_str()),
            ("cross-origin" | "integrity" | "referrer-policy", None) => false,
            _ => true,
        };
        if !ok {
            return false;
        }
        seen.push(name);
    }
    true
}

#[cfg(test)]
mod tests {
    fn invalid(p: &str, v: &str) -> bool {
        super::check(p, v) == Some(false)
    }

    #[test]
    fn grammars_reject_what_the_cascade_would_ignore() {
        for (p, v) in [
            ("justify-items", "auto"),
            ("justify-items", "space-around"),
            ("justify-items", "legacy legacy"),
            ("align-self", "left"),
            ("justify-content", "baseline"),
            ("align-items", "baseline first"),
            ("background-image", "\"a.png\" cross-origin(anonymous)"),
            ("gap", "normal 10px normal"),
            ("color-scheme", "light only dark"),
            ("color-scheme", "light, dark"),
            ("text-wrap", "pretty balance"),
            ("mask-composite", "xor"),
            ("animation-duration", "0"),
            ("animation-duration", "1s, initial"),
            ("animation-iteration-count", "-2"),
            ("text-shadow", "10px 20px -30px"),
            ("flex", "9 none"),
            ("flex", "1 2 calc(0)"),
            ("transform-origin", "1px 2px 3%"),
            ("transform-origin", "top 1px"),
            ("background-image", "radial-gradient(at center left 1px, red, blue)"),
            ("column-gap", "-10%"),
            ("row-gap", "auto"),
            ("box-shadow", "1 2"),
            ("box-shadow", "red 1px 2px blue"),
            ("box-shadow", "4px inset -4px"),
            ("box-shadow", "1px 1px -1px"),
            ("box-shadow", "1px calc(2px + 2%)"),
            ("background-image", "url(\"a.png\" cross-origin())"),
            ("background-image", "url(\"a.png\" foo foo)"),
            ("background-image", "url(a.png integrity(\"x\"))"),
            ("font-kerning", "normal auto"), // E149-M4
        ] {
            assert!(invalid(p, v), "{p}: {v}");
        }
        for (p, v) in [
            ("justify-items", "legacy center"),
            ("justify-items", "unsafe left"),
            ("align-items", "first baseline"),
            ("justify-self", "auto"),
            ("align-content", "space-evenly"),
            ("box-shadow", "inset green 4px -4px 0 0"),
            ("box-shadow", "1px -2px inset, red -3px 4px"),
            ("box-shadow", "1px 1px calc(-1px)"),
            ("background-image", "url(\"a.png\" cross-origin(anonymous) integrity(\"x\") foo)"),
            ("background-image", "url(a.png)"),
            ("gap", "normal calc(20% + 10px)"),
            ("column-gap", "0"),
            ("color-scheme", "only light purple"),
            ("text-wrap", "nowrap balance"),
            ("animation-duration", "auto, 2ms"),
            ("transition-delay", "-1s"),
            ("flex", "calc(-1) calc(-1) 0"),
            ("flex", "6px 4 5"),
            ("transform-origin", "center left 6px"),
            ("background-image", "radial-gradient(at bottom 10% right 20%, red, blue)"),
            ("background-image", "conic-gradient(from 10deg at 10% 20px, red, blue)"),
        ] {
            assert!(!invalid(p, v), "{p}: {v}");
        }
    }

    /// E149-M4: what is across comes first.
    #[test]
    fn positions_are_written_in_one_order() {
        let of = |v: &str| super::images_text("object-position", v);
        assert_eq!(of("bottom 10% right 20%"), "right 20% bottom 10%");
        assert_eq!(of("center left"), "left center");
        assert_eq!(of("top"), "center top");
        assert_eq!(of("10%"), "10% center");
        assert_eq!(of("calc(1px + 2%) top"), "calc(1px + 2%) top");
        let of = |v: &str| super::images_text("background-image", v);
        assert_eq!(
            of("radial-gradient(circle at top center, red), conic-gradient(at bottom right, red)"),
            "radial-gradient(circle at center top, red), conic-gradient(at right bottom, red)"
        );
        assert_eq!(of("linear-gradient(red, blue)"), "linear-gradient(red, blue)");
    }

    // E139-M6
    #[test]
    fn animations_and_transitions() {
        for (prop, value) in [
            ("animation-timing-function", "steps(2, start), cubic-bezier(0, -1, 1, 2)"),
            ("animation-name", "none, some-name, -x"),
            ("animation", "ease-in ease-out 1s"),
            ("animation", "k 1s -1s infinite both paused steps(3)"),
            ("transition-property", "none"),
            ("transition", "opacity 1s allow-discrete, all 2s ease 1s"),
        ] {
            assert_eq!(super::check(prop, value), Some(true), "{prop}: {value}");
        }
        for (prop, value) in [
            ("animation-timing-function", "cubic-bezier(2, 0, 0, 0)"),
            ("transition-timing-function", "steps(1, jump-none)"),
            ("animation-direction", "auto"),
            ("animation-fill-mode", "both none"),
            ("animation-name", "a b"),
            ("animation", "-1s k"),
            ("transition-property", "left, none"),
            ("transition", "1s 2s 3s"),
        ] {
            assert_eq!(super::check(prop, value), Some(false), "{prop}: {value}");
        }
    }
}
