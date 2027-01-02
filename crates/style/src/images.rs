//! E215-M7: the functions that are an `<image>` as text: which are valid, and how CSSOM writes
//! them (CSS Images 4 §2, §3, §7).

use starfish_css::{math_types, serialize_specified_math, ColorMix};

use crate::grammar::{length, position, position_order};
use crate::properties::strip_quotes;
use crate::serialize::{num, quoted};

/// `value` with each image function in it as it is specified; `None`: one is not valid.
pub(crate) fn specified(value: &str) -> Option<String> {
    let (mut out, mut done) = (String::new(), 0);
    for t in split_commas(value).into_iter().flat_map(split_words) {
        let at = t.as_ptr() as usize - value.as_ptr() as usize; // (A part of `value`.)
        out += &value[done..at];
        out += &image(t, false)?;
        done = at + t.len();
    }
    Some(out + &value[done..])
}

/// The image function `t` as the computed value has it, but for its lengths and colours.
pub(crate) fn computed(t: &str) -> Option<String> {
    image(t, true)
}

/// What is not known here, or not one function, stays as it is.
fn image(t: &str, computed: bool) -> Option<String> {
    let same = Some(t.to_string());
    let lower = t.to_ascii_lowercase();
    let Some((name, args)) = function(t) else { return same };
    // (These can stand for anything.)
    if ["var(", "attr(", "env(", "if("].iter().any(|f| lower.contains(f)) {
        return same;
    }
    let name = name.to_ascii_lowercase();
    match name.strip_prefix("repeating-").unwrap_or(&name) {
        "linear-gradient" | "radial-gradient" | "conic-gradient" => {
            Some(format!("{name}({})", gradient(&name, args, computed)?))
        }
        "image" => Some(format!("image({})", color(args.trim(), computed)?)),
        "image-set" | "-webkit-image-set" => {
            let options = split_commas(args).into_iter().map(|o| set_option(o, computed));
            Some(format!("image-set({})", options.collect::<Option<Vec<_>>>()?.join(", ")))
        }
        "cross-fade" => {
            let parts = split_commas(args).into_iter().map(|p| fade_part(p, computed));
            Some(format!("cross-fade({})", parts.collect::<Option<Vec<_>>>()?.join(", ")))
        }
        _ => same,
    }
}

/// `s` cut where `cut` is, outside of strings and brackets.
fn split(s: &str, cut: fn(char) -> bool) -> Vec<&str> {
    let (mut out, mut from, mut depth, mut quote, mut escaped) = (Vec::new(), 0, 0, None, false);
    for (i, c) in s.char_indices() {
        match quote {
            _ if escaped => escaped = false,
            _ if c == '\\' => escaped = true,
            Some(q) if c == q => quote = None,
            Some(_) => {}
            None if matches!(c, '"' | '\'') => quote = Some(c),
            None if depth == 0 && cut(c) => {
                out.push(&s[from..i]);
                from = i + c.len_utf8();
            }
            None => depth += i32::from(c == '(') - i32::from(c == ')'),
        }
    }
    out.push(&s[from..]);
    out
}

fn split_commas(s: &str) -> Vec<&str> {
    split(s, |c| c == ',')
}

fn split_words(s: &str) -> Vec<&str> {
    let mut words = split(s, |c| c.is_ascii_whitespace());
    words.retain(|w| !w.is_empty());
    words
}

/// The name and the arguments of `t` where it is one function.
/// Whether `name` is a function that stands for an image.
pub(crate) fn is(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    name.ends_with("-gradient") || matches!(&*name, "url" | "src" | "image" | "image-set" | "-webkit-image-set" | "cross-fade" | "-webkit-cross-fade")
}

fn function(t: &str) -> Option<(&str, &str)> {
    let (name, rest) = t.split_once('(')?;
    // (More after its bracket leaves a `)` outside of all others in what is before the last.)
    let one = split(rest, |c| c == ')').len() == 2;
    rest.strip_suffix(')').filter(|_| one && !name.is_empty()).map(|args| (name, args))
}

fn is_color(t: &str) -> bool {
    let lower = t.to_ascii_lowercase();
    lower.starts_with("light-dark(") || crate::grammar::color(&lower)
}

fn color(t: &str, computed: bool) -> Option<String> {
    if !is_color(t) {
        return None;
    }
    if computed {
        let transparent = t.eq_ignore_ascii_case("transparent");
        return Some(if transparent { "rgba(0, 0, 0, 0)" } else { t }.into());
    }
    Some(starfish_css::serialize_specified_color(t).unwrap_or_else(|| t.into()))
}

/// Whether the math function `t` gives a `kind` (and a percentage, if `percent`). One that is
/// not read here does.
fn math(t: &str, kind: &str, percent: bool) -> bool {
    math_types(t).is_some_and(|all| all.iter().all(|&(ty, p)| {
        (ty == kind || percent && ty == "percent") && (percent || !p)
    }))
}

fn is_angle(t: &str) -> bool {
    let t = t.to_ascii_lowercase();
    if t.contains('(') {
        return math(&t, "angle", false);
    }
    let number = ["deg", "grad", "rad", "turn"].iter().find_map(|u| t.strip_suffix(u));
    t == "0" || number.is_some_and(|n| n.parse::<f32>().is_ok())
}

/// Where a colour stop of a gradient is.
fn is_stop(t: &str, conic: bool) -> bool {
    let lower = t.to_ascii_lowercase();
    if !conic {
        return length(&lower, false, true).unwrap_or(lower.contains('(')) && !lower.contains("deg");
    }
    // (`math_types` knows no sum of an angle and a percentage.)
    let both = lower.contains('%') && ["deg", "rad", "turn"].iter().any(|u| lower.contains(u));
    let percent = lower.strip_suffix('%').is_some_and(|n| n.parse::<f32>().is_ok());
    is_angle(t) || percent || lower.contains('(') && (both || math(&lower, "angle", true))
}

fn gradient(name: &str, args: &str, computed: bool) -> Option<String> {
    let conic = name.ends_with("conic-gradient");
    let mut groups: Vec<Vec<&str>> = split_commas(args).into_iter().map(split_words).collect();
    let mut out = Vec::new();
    let modern = groups.iter().flatten().any(|t| crate::gradient::modern(t));
    if groups[0].is_empty() {
        return None;
    }
    if !groups[0].iter().any(|t| is_color(t)) {
        let before = prelude(name, &groups.remove(0), modern, computed)?;
        out.extend((!before.is_empty()).then_some(before));
    }
    let mut hint = true; // No two of them in a row, nor one at an end.
    for group in &groups {
        let at = group.iter().position(|t| is_color(t));
        let mut words = group.clone();
        let paint = at.map(|i| words.remove(i));
        if !words.iter().all(|t| is_stop(t, conic)) {
            return None;
        }
        match (paint, words.len()) {
            (None, 1) if !hint => hint = true,
            (Some(paint), 0..=2) if at == Some(0) || at == Some(words.len()) => {
                hint = false;
                out.push([vec![&*color(paint, computed)?], words].concat().join(" "));
                continue;
            }
            _ => return None,
        }
        out.push(words.join(" "));
    }
    (!hint).then(|| out.join(", "))
}

/// What is before the stops, without what goes without saying.
fn prelude(name: &str, words: &[&str], modern: bool, computed: bool) -> Option<String> {
    let is = |t: &str, w: &str| t.eq_ignore_ascii_case(w);
    let mut words = words.to_vec();
    let mut mix = String::new();
    if let Some(i) = words.iter().position(|t| is(t, "in")) {
        // `in <space> [<method> hue]?` is before or after the rest.
        let hue = words.get(i + 3).is_some_and(|t| is(t, "hue"));
        let end = i + if hue { 4 } else { 2 };
        if end > words.len() || i > 0 && end < words.len() {
            return None;
        }
        let of: Vec<String> = words.drain(i..end).map(|t| t.to_ascii_lowercase()).collect();
        ColorMix::parse(&of.join(" "))?;
        let space = if of[1] == "xyz" { "xyz-d65" } else { &of[1] };
        mix = format!("in {space}");
        if hue && of[2] != "shorter" {
            mix += &format!(" {} hue", of[2]);
        }
        if mix == if modern { "in oklab" } else { "in srgb" } {
            mix.clear();
        }
        if words.is_empty() {
            return Some(mix);
        }
    }
    let lower: Vec<String> = words.iter().map(|t| t.to_ascii_lowercase()).collect();
    let lower: Vec<&str> = lower.iter().map(|t| &**t).collect();
    let mut rest = if name.ends_with("linear-gradient") {
        let side = |t: &str| [["left", "right"], ["top", "bottom"]].iter().position(|s| s.contains(&t));
        match lower[..] {
            [a] if is_angle(a) => {}
            ["to", a] if side(a).is_some() => {}
            ["to", a, b] if side(a).zip(side(b)).is_some_and(|(a, b)| a != b) => {}
            _ => return None,
        }
        lower.join(" ")
    } else {
        let at = lower.iter().position(|t| *t == "at");
        let (shape, place) = lower.split_at(at.unwrap_or(lower.len()));
        let mut out = if name.ends_with("conic-gradient") {
            match shape {
                [] => String::new(),
                ["from", a] if is_angle(a) => shape.join(" "),
                _ => return None,
            }
        } else {
            radial(shape)?
        };
        if at.is_some() {
            let place = &place[1..];
            if !position(place) {
                return None;
            }
            let place = if computed { from_edges(place) } else { position_order(&place.join(" ")) };
            if !(computed && place == "50% 50%") {
                out += &format!(" at {place}");
            }
        }
        out.trim().to_string()
    };
    if !mix.is_empty() {
        rest = format!("{rest} {mix}").trim().to_string();
    }
    Some(rest)
}

/// `[circle | ellipse] || <size>`
fn radial(words: &[&str]) -> Option<String> {
    const SIZES: [&str; 4] = ["closest-side", "closest-corner", "farthest-side", "farthest-corner"];
    let at = words.iter().position(|t| matches!(*t, "circle" | "ellipse"));
    let shape = at.map(|i| words[i]);
    let size = match at {
        Some(0) => &words[1..],
        Some(i) if i + 1 == words.len() => &words[..i],
        Some(_) => return None,
        None => words,
    };
    let radius = |t: &&str, percent| length(t, true, percent).unwrap_or(t.contains('('));
    let ok = match size {
        [] => true,
        [word] if SIZES.contains(word) => true,
        [r] => return (shape != Some("ellipse") && radius(r, false)).then(|| r.to_string()),
        [x, y] => return (shape != Some("circle") && radius(x, true) && radius(y, true)).then(|| size.join(" ")),
        _ => false,
    };
    ok.then(|| words.join(" "))
}

/// A valid `<position>` as two distances from the left and the top.
fn from_edges(words: &[&str]) -> String {
    let word = |t: &str| match t {
        "left" | "top" => "0%".into(),
        "center" => "50%".into(),
        "right" | "bottom" => "100%".into(),
        t => t.to_string(),
    };
    let ordered = position_order(&words.join(" "));
    match split_words(&ordered)[..] {
        [y @ ("top" | "bottom")] => format!("50% {}", word(y)),
        [x] => format!("{} 50%", word(x)),
        [a, by, b, down] => {
            let from = |edge: &str, by: &str| match (edge, by.strip_suffix('%').and_then(|p| p.parse::<f32>().ok())) {
                ("left" | "top", _) => by.to_string(),
                (_, Some(p)) => num(100.0 - p) + "%",
                _ => format!("calc(100% - {by})"),
            };
            format!("{} {}", from(a, by), from(b, down))
        }
        ref two => two.iter().map(|t| word(t)).collect::<Vec<_>>().join(" "),
    }
}

/// `[<image> | <string>] [<resolution> || type(<string>)]?`
fn set_option(option: &str, computed: bool) -> Option<String> {
    let words = split_words(option);
    let (first, rest) = words.split_first()?;
    let string = |t: &str| {
        let quote = t.chars().next().filter(|c| matches!(c, '"' | '\''))?;
        let escaped = |t: String| t.replace(&format!("\\{quote}"), &quote.to_string());
        (t.len() > 1 && t.ends_with(quote)).then(|| escaped(strip_quotes(t)))
    };
    let lower = first.to_ascii_lowercase();
    let picture = match string(first) {
        Some(url) => format!("url({})", quoted(&url)),
        // None in itself, at any depth.
        None if lower.contains("image-set(") => return None,
        None => match function(first)? {
            (name, args) if name.eq_ignore_ascii_case("url") => {
                format!("url({})", quoted(&strip_quotes(args.trim())))
            }
            _ => image(first, computed)?,
        },
    };
    let (mut at, mut kind) = (None, None);
    for t in rest {
        match function(t) {
            Some((name, args)) if name.eq_ignore_ascii_case("type") && kind.is_none() => {
                let [one] = split_words(args)[..] else { return None };
                kind = Some(format!(" type({})", quoted(&string(one)?)));
            }
            _ if at.is_none() => at = Some(resolution(t, computed)?),
            _ => return None,
        }
    }
    let one = if computed { "1dppx" } else { "1x" };
    Some(format!("{picture} {}{}", at.as_deref().unwrap_or(one), kind.unwrap_or_default()))
}

fn resolution(t: &str, computed: bool) -> Option<String> {
    let comps = starfish_css::parse_component_values(t);
    let [c] = &comps[..] else { return None };
    let lower = t.to_ascii_lowercase();
    if lower.contains('(') && !math(&lower, "resolution", false) {
        return None;
    }
    let at = crate::properties::resolution(c).filter(|r| *r >= 0.0)?;
    Some(if computed { num(at) + "dppx" } else { lower })
}

/// `<percentage [0,100]>? && [<image> | <color>]`
fn fade_part(part: &str, computed: bool) -> Option<String> {
    let mut words = split_words(part);
    let percent = |t: &str| {
        let lower = t.to_ascii_lowercase();
        let of = |s: &str| s.strip_suffix('%').and_then(|n| n.parse::<f32>().ok());
        match lower.contains('(') {
            false => of(&lower).filter(|p| (0.0..=100.0).contains(p)).map(|_| lower),
            true if !["calc(", "min(", "max(", "clamp("].iter().any(|f| lower.starts_with(f)) => None,
            true if !math(&lower, "percent", true) => None,
            true => {
                let text = serialize_specified_math(&lower)?;
                let sum = text.strip_prefix("calc(").and_then(|m| of(m.strip_suffix(')')?));
                Some(sum.filter(|_| computed).map_or(text, |p| num(p.clamp(0.0, 100.0)) + "%"))
            }
        }
    };
    let by = words.iter().find_map(|t| percent(t));
    words.retain(|t| percent(t).is_none());
    let [picture] = words[..] else { return None };
    let picture = match color(picture, computed) {
        Some(color) => color,
        None => function(picture).and_then(|_| image(picture, computed))?,
    };
    Some(by.map_or(picture.clone(), |p| format!("{picture} {p}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn as_specified() {
        for (value, text) in [
            ("url(a.png), none", "url(a.png), none"),
            ("linear-gradient(in lab 30deg, red, 50%, blue)", "linear-gradient(30deg in lab, red, 50%, blue)"),
            ("linear-gradient(to right in srgb, red, blue)", "linear-gradient(to right, red, blue)"),
            ("linear-gradient(in srgb, color(srgb 1 0 0), blue)", "linear-gradient(in srgb, color(srgb 1 0 0), blue)"),
            ("linear-gradient(in oklab, color(srgb 1 0 0), blue)", "linear-gradient(color(srgb 1 0 0), blue)"),
            ("conic-gradient(in hsl shorter hue from 1deg, red)", "conic-gradient(from 1deg in hsl, red)"),
            ("radial-gradient(ellipse 50% 40em, 5px red 9px)", ""),
            ("radial-gradient(ellipse 50% 40em, 5px 9px red)", "radial-gradient(50% 40em, red 5px 9px)"),
            ("no-repeat radial-gradient(at top right, red 0) left", "no-repeat radial-gradient(at right top, red 0) left"),
            ("image(rgb(0 128 255))", "image(rgb(0, 128, 255))"),
            ("-webkit-image-set('a' type('image/png') 1x, url(b))", "image-set(url(\"a\") 1x type(\"image/png\"), url(\"b\") 1x)"),
            ("cross-fade(20% red, image(red))", "cross-fade(red 20%, image(red))"),
        ] {
            assert_eq!(specified(value).unwrap_or_default(), text, "{value}");
        }
        for bad in [
            "linear-gradient()", "linear-gradient(, red)", "conic-gradient(, red)", "linear-gradient(red, 5%)", "linear-gradient(5%, red)",
            "linear-gradient(red, 5%, 6%, blue)", "linear-gradient(red calc(5% + 3deg), blue)", "linear-gradient(in, red)",
            "linear-gradient(in hsl longer, red)", "linear-gradient(lab shorter hue, red)", "linear-gradient(red, in lab)",
            "radial-gradient(circle 1px 2px, red)", "conic-gradient(from calc(5% + 3deg), red)", "image()", "image(none)",
            "image(red, blue)", "image(url(a))", "image-set('a' -1x)", "image-set('a' 1)", "image-set('a' calc(2x - 1))",
            "image-set('a' 1x 2x)", "image-set(image-set('a') 1x)", "image-set(type('image/png') 'a')",
            "image-set('a' type(image/png))", "cross-fade(red blue)", "cross-fade(101% red, blue)", "cross-fade(20%, blue)",
        ] {
            assert_eq!(specified(bad), None, "{bad}");
        }
    }

    #[test]
    fn as_computed() {
        for (value, text) in [
            ("radial-gradient(at center, red)", "radial-gradient(red)"),
            ("conic-gradient(at bottom 10% right 20px, transparent)", "conic-gradient(at calc(100% - 20px) 90%, rgba(0, 0, 0, 0))"),
            ("radial-gradient(at left, red)", "radial-gradient(at 0% 50%, red)"),
            ("image-set('a' 48dpi, 'b' calc(-1 * 1x))", "image-set(url(\"a\") 0.5dppx, url(\"b\") 0dppx)"),
            ("cross-fade(calc(-200%) red, blue)", "cross-fade(red 0%, blue)"),
        ] {
            assert_eq!(computed(value).unwrap_or_default(), text, "{value}");
        }
    }
}
