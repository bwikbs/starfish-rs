//! E200-M1: the declared values of properties the engine does nothing with, or takes for
//! another value that lays out the same: `getComputedStyle` gives them back, lengths in
//! `px` and colours as `rgb()`. Nothing else reads them, and `@supports` does not either.

use std::rc::Rc;

use starfish_css::Component;

use crate::serialize::{color, degrees, length as length_text, num, quoted};
use crate::{ComputedStyle, Length};

pub(crate) type Kept = Option<Rc<Vec<(&'static str, String)>>>;

enum Kind {
    Words(&'static [&'static str]),
    /// `<length-percentage>`, or one of the words.
    LengthOr(&'static [&'static str]),
    Length,
    Color,
    /// `<number>` or a percentage.
    Number,
    /// Kept as it is written: names have their case.
    Names,
    /// Not checked.
    Any,
    /// `<image>`s: kept when one is not a `url()`.
    Image,
    /// Of CSS Box Alignment: kept when the engine takes it for another.
    Align,
    /// E216-M2: of `text_lines`: kept when the engine has no value of its own for it.
    TextLine,
}
use Kind::*;

/// (name, inherited, value), by name.
const PROPS: &[(&str, bool, Kind)] = &[
    ("-webkit-box-align", false, Words(&["stretch", "start", "end", "center", "baseline"])),
    ("-webkit-box-direction", true, Words(&["normal", "reverse"])),
    ("-webkit-box-flex", false, Number),
    ("-webkit-box-ordinal-group", false, Number),
    ("-webkit-box-pack", false, Words(&["start", "end", "center", "justify"])),
    ("-webkit-box-reflect", false, Any),
    ("-webkit-font-smoothing", true, Words(&["auto", "none", "antialiased", "subpixel-antialiased"])),
    ("-webkit-tap-highlight-color", true, Color),
    ("-webkit-text-fill-color", true, Color),
    ("-webkit-text-security", true, Words(&["none", "disc", "circle", "square"])),
    ("-webkit-text-stroke-color", true, Color),
    ("-webkit-text-stroke-width", true, Length),
    ("-webkit-user-drag", false, Words(&["auto", "none", "element"])),
    ("align-content", false, Align),
    ("align-items", false, Align),
    ("align-self", false, Align),
    ("animation-range-end", false, Any),
    ("animation-range-start", false, Any),
    ("animation-timeline", false, Any),
    ("background-image", false, Image),
    ("baseline-source", false, Words(&["auto", "first", "last"])),
    ("border-image-source", false, Image),
    ("box-decoration-break", false, Words(&["slice", "clone"])),
    ("clip-rule", true, Words(&["nonzero", "evenodd"])),
    ("color-interpolation", true, Words(&["auto", "srgb", "linearrgb"])),
    ("color-interpolation-filters", true, Words(&["auto", "srgb", "linearrgb"])),
    ("color-rendering", true, Words(&["auto", "optimizespeed", "optimizequality"])),
    ("color-scheme", true, Any),
    ("contain-intrinsic-height", false, Any),
    ("contain-intrinsic-width", false, Any),
    ("content", false, Image),
    ("field-sizing", false, Words(&["fixed", "content"])),
    ("flood-color", false, Color),
    ("flood-opacity", false, Number),
    ("font-language-override", true, Any),
    ("font-palette", true, Names),
    ("font-variant-alternates", true, Any),
    ("font-variant-emoji", true, Words(&["normal", "text", "emoji", "unicode"])),
    ("font-variant-position", true, Words(&["normal", "sub", "super"])),
    ("forced-color-adjust", true, Words(&["auto", "none", "preserve-parent-color"])),
    ("interactivity", true, Words(&["auto", "inert"])),
    ("interpolate-size", true, Words(&["numeric-only", "allow-keywords"])),
    ("justify-content", false, Align),
    ("justify-items", false, Align),
    ("justify-self", false, Align),
    ("letter-spacing", true, TextLine),
    ("lighting-color", false, Color),
    ("list-style-image", true, Image),
    ("mask-image", false, Image),
    ("mask-mode", false, Any),
    ("mask-type", false, Words(&["luminance", "alpha"])),
    ("math-depth", true, Number),
    ("math-shift", true, Words(&["normal", "compact"])),
    ("math-style", true, Words(&["normal", "compact"])),
    ("offset-anchor", false, Any),
    ("offset-distance", false, Length),
    ("offset-path", false, Any),
    ("offset-position", false, Any),
    ("offset-rotate", false, Any),
    ("overflow-anchor", false, Words(&["auto", "none"])),
    ("overscroll-behavior-x", false, Words(&["auto", "contain", "none", "chain"])),
    ("overscroll-behavior-y", false, Words(&["auto", "contain", "none", "chain"])),
    ("print-color-adjust", true, Words(&["economy", "exact"])),
    ("reading-order", false, Number),
    ("ruby-align", true, Words(&["space-around", "start", "center", "space-between"])),
    ("ruby-overhang", true, Words(&["auto", "spaces", "none"])),
    ("ruby-position", true, Words(&["over", "under", "inter-character", "alternate"])),
    ("scroll-behavior", false, Words(&["auto", "smooth"])),
    ("scroll-initial-target", false, Words(&["none", "nearest"])),
    ("scroll-margin-bottom", false, Length),
    ("scroll-margin-left", false, Length),
    ("scroll-margin-right", false, Length),
    ("scroll-margin-top", false, Length),
    ("scroll-padding-bottom", false, LengthOr(&["auto"])),
    ("scroll-padding-left", false, LengthOr(&["auto"])),
    ("scroll-padding-right", false, LengthOr(&["auto"])),
    ("scroll-padding-top", false, LengthOr(&["auto"])),
    ("scroll-snap-align", false, TextLine),
    ("scroll-snap-stop", false, Words(&["normal", "always"])),
    ("scroll-snap-type", false, TextLine),
    ("scroll-target-group", false, Words(&["none", "auto"])),
    ("scroll-timeline-axis", false, Words(&["block", "inline", "x", "y"])),
    ("scroll-timeline-name", false, Names),
    ("shape-image-threshold", false, Number),
    ("shape-outside", false, Any),
    ("shape-rendering", true, Words(&["auto", "optimizespeed", "crispedges", "geometricprecision"])),
    ("speak", true, Words(&["normal", "none", "spell-out"])),
    ("text-autospace", true, TextLine),
    ("text-combine-upright", true, Words(&["none", "all"])),
    ("text-decoration-inset", false, TextLine),
    ("text-decoration-line", false, TextLine),
    ("text-decoration-skip-ink", true, TextLine),
    ("text-decoration-skip-spaces", true, TextLine),
    ("text-decoration-thickness", false, TextLine),
    ("text-emphasis-position", true, TextLine),
    ("text-emphasis-style", true, Any),
    ("text-group-align", false, TextLine),
    ("text-rendering", true, Words(&["auto", "optimizespeed", "optimizelegibility", "geometricprecision"])),
    ("text-size-adjust", true, Any),
    ("text-underline-offset", true, TextLine),
    ("text-underline-position", true, TextLine),
    ("timeline-scope", false, Names),
    ("view-timeline-axis", false, Words(&["block", "inline", "x", "y"])),
    ("view-timeline-inset", false, Any),
    ("view-timeline-name", false, Names),
    ("view-transition-class", false, Names),
    ("view-transition-group", false, Names),
    ("view-transition-name", false, Names),
    ("will-change", false, Any),
    ("word-space-transform", true, TextLine),
    ("word-spacing", true, TextLine),
    ("zoom", false, Number),
];

/// What the engine's own value does not tell apart (`last baseline` is laid out as `flex-end`).
const ALIGN: &[&str] =
    &["safe", "unsafe", "baseline", "start", "end", "self-start", "self-end", "stretch", "legacy", "left", "right"];

fn property(name: &str) -> Option<&'static (&'static str, bool, Kind)> {
    PROPS.binary_search_by(|p| p.0.cmp(name)).ok().map(|i| &PROPS[i])
}

/// Whether the kept value goes before the one the engine computes.
pub(crate) fn is_own(name: &str) -> bool {
    property(name).is_some_and(|p| matches!(p.2, Align | Image | TextLine))
}

impl ComputedStyle {
    pub(crate) fn kept(&self, name: &str) -> Option<&str> {
        self.kept.as_ref()?.iter().find(|p| p.0 == name).map(|p| &*p.1)
    }

    /// E234-M3: the words of `view-transition-name`, `-class` or `-group`; none of them for
    /// `none` and `normal`.
    pub fn view_transition(&self, name: &str) -> Vec<String> {
        use starfish_css::tokenizer::{Token, Tokenizer};
        let text = self.kept(name).filter(|v| !["none", "normal"].contains(v)).unwrap_or("");
        let mut from = Tokenizer::new(text);
        let words = std::iter::from_fn(|| Some(from.next_token()).filter(|t| *t != Token::Eof));
        words.filter_map(|t| if let Token::Ident(w) = t { Some(w) } else { None }).collect()
    }

    /// E217-M3
    pub fn ruby_align(&self) -> &str {
        self.kept("ruby-align").unwrap_or("space-around")
    }

    /// E217-M4: `ruby-overhang: auto`; `none` is the same as `spaces`.
    pub fn ruby_overhangs(&self) -> bool {
        self.kept("ruby-overhang").is_none_or(|v| v == "auto")
    }

    /// E216-M1: `ruby-position: under`.
    pub fn ruby_under(&self) -> bool {
        self.kept("ruby-position") == Some("under")
    }

    fn keep(&mut self, name: &'static str, value: Option<String>) {
        if self.kept(name) == value.as_deref() {
            return;
        }
        // E215-M4: `[auto]? [none | <length>]`
        let axis = ["contain-intrinsic-width", "contain-intrinsic-height"].iter().position(|n| *n == name);
        if let Some(axis) = axis {
            let length = value.as_deref().and_then(|v| v.rsplit(' ').next()?.strip_suffix("px")?.parse().ok());
            self.contain_intrinsic[axis] = length;
        }
        let kept = Rc::make_mut(self.kept.get_or_insert_with(Default::default));
        kept.retain(|p| p.0 != name);
        kept.extend(value.map(|v| (name, v)));
        if kept.is_empty() {
            self.kept = None;
        }
    }
}

/// What the children of an element start with.
pub(crate) fn inherited(kept: &Kept) -> Kept {
    let all = kept.as_ref()?;
    let passes = |p: &&(&str, String)| property(p.0).is_some_and(|p| p.1);
    match all.iter().filter(passes).count() {
        0 => None,
        n if n == all.len() => kept.clone(),
        _ => Some(Rc::new(all.iter().filter(passes).cloned().collect())),
    }
}

/// `name` of `dst` as `src` has it.
pub(crate) fn copy(dst: &mut ComputedStyle, src: &ComputedStyle, name: &str) {
    if dst.kept.is_none() && src.kept.is_none() {
        return;
    }
    for name in longhands(dst, name) {
        dst.keep(name, src.kept(name).map(str::to_string));
    }
}

/// The properties here that `name` sets, in the order of its values.
fn longhands(style: &ComputedStyle, name: &str) -> Vec<&'static str> {
    if let Some(p) = property(name) {
        return vec![p.0];
    }
    let own: &[&str] = match name {
        "overscroll-behavior" => &["overscroll-behavior-x", "overscroll-behavior-y"],
        "contain-intrinsic-size" => &["contain-intrinsic-width", "contain-intrinsic-height"],
        "text-emphasis" => &["text-emphasis-style"],
        "-webkit-text-stroke" => &["-webkit-text-stroke-width", "-webkit-text-stroke-color"],
        "border-image" => &["border-image-source"],
        "mask" => &["mask-image", "mask-mode"],
        "background" => &["background-image"],
        "vertical-align" => &["baseline-source"],
        // (They are kept by side, see below.)
        _ if name.starts_with("scroll-") && (name.ends_with("-block") || name.ends_with("-inline")) => &[],
        _ => crate::shorthands::longhands(name).unwrap_or_default(),
    };
    if !own.is_empty() {
        return own.iter().filter_map(|n| property(n)).map(|p| p.0).collect();
    }
    if !name.starts_with("scroll-") && !name.contains("overscroll-") && !name.starts_with("contain-") {
        return Vec::new();
    }
    // A logical one, or two of them.
    let of = |n: &str| crate::serialize::physical(style, n).and_then(|n| property(&n)).map(|p| p.0);
    match of(name) {
        Some(n) => vec![n],
        None => ["start", "end"].iter().filter_map(|e| of(&format!("{name}-{e}"))).collect(),
    }
}

/// `name: comps` is declared; an invalid value changes nothing. `length` reads a length.
pub(crate) fn apply(
    style: &mut ComputedStyle,
    name: &str,
    comps: &[Component],
    length: &dyn Fn(&[Component]) -> Option<Length>,
) {
    let word = |c: &Component, of: &[&str]| {
        matches!(c, Component::Keyword(k) if of.iter().any(|w| k.eq_ignore_ascii_case(w)))
    };
    // (`copy` has seen to these.)
    if matches!(comps, [] | [_]) && comps.first().is_none_or(|c| word(c, &["inherit", "initial", "unset", "revert", "revert-layer", "revert-rule"])) {
        return;
    }
    // E215-M4
    let sized = name.starts_with("contain-intrinsic-").then(|| longhands(style, name));
    let own = sized.filter(|to| to.len() == 1).map_or(name, |to| to[0]);
    if let Some((name, _, kind)) = property(own) {
        if let Some(v) = value(kind, name, comps, length) {
            // The words the engine knows need no room.
            let same = matches!(kind, Align) && !comps.iter().any(|c| word(c, ALIGN));
            let same = same || v == "legacy" || matches!(kind, Image) && !v.contains(['(', ',']);
            let same = same || matches!(kind, TextLine) && crate::text_lines::known(name, &v);
            style.keep(name, (!same).then_some(v));
        }
        return;
    }
    // E237-M1
    if name == "text-spacing" {
        let words: Vec<_> = comps.iter().map(|c| if let Component::Keyword(k) = c { k.as_str() } else { "," }).collect();
        if let Some(all) = crate::shorthands::expand(name, &words.join(" ")) {
            let space = all.into_iter().next().map(|p| p.1).filter(|v| !crate::text_lines::known("text-autospace", v));
            style.keep("text-autospace", space);
        }
        return;
    }
    if !name.contains('-') && !matches!(name, "mask" | "font" | "border" | "background") {
        return;
    }
    if matches!(name, "background" | "mask") {
        if name == "mask" {
            style.keep("mask-mode", None);
        }
        let image = image_layers(comps);
        style.keep(if name == "mask" { "mask-image" } else { "background-image" }, image.map(|v| text(&v, false, length)));
        return;
    }
    if name.starts_with("place-") && style.kept.is_none() && !comps.iter().any(|c| word(c, ALIGN)) {
        return;
    }
    let to = longhands(style, name);
    // Of one or two: `first second?`, or one for both; or one in four.
    let parts: Vec<Option<&[Component]>> = match name {
        _ if name.starts_with("place-") => {
            let Some((a, b)) = crate::properties::align_pair(comps) else { return };
            vec![Some(a), Some(b)]
        }
        "contain-intrinsic-size" => {
            let first = 1 + usize::from(comps.len() > 1 && word(&comps[0], &["auto"]));
            vec![Some(&comps[..first]), Some(if first < comps.len() { &comps[first..] } else { comps })]
        }
        n if n.starts_with("scroll-") || n.starts_with("overscroll-") => {
            let at = |i: usize| comps.get(i).map(std::slice::from_ref);
            let side = |i: usize| match i {
                0 => at(0),
                1 => at(1).or(at(0)),
                2 => at(2).or(at(0)),
                _ => at(3).or(at(1)).or(at(0)),
            };
            (0..to.len()).map(side).collect()
        }
        "text-emphasis" | "border-image" | "list-style" | "-webkit-text-stroke" | "text-decoration" => {
            let fits = |n: &str, c: &Component| match n {
                "border-image-source" | "list-style-image" => is_image(c),
                "text-emphasis-style" => {
                    matches!(c, Component::Keyword(k) if !k.eq_ignore_ascii_case("currentcolor"))
                        || matches!(c, Component::Str(_))
                }
                "text-decoration-line" => {
                    word(c, &["none", "underline", "overline", "line-through", "blink", "spelling-error", "grammar-error"])
                }
                "text-decoration-thickness" => {
                    word(c, &["auto", "from-font"]) || length(std::slice::from_ref(c)).is_some_and(|l| l != Length::Auto)
                }
                "-webkit-text-stroke-width" => length(std::slice::from_ref(c)).is_some(),
                "-webkit-text-stroke-color" => matches!(c, Component::Color(_)),
                _ => false,
            };
            let run = |n: &&str| {
                let i = comps.iter().position(|c| fits(n, c))?;
                Some(&comps[i..i + comps[i..].iter().take_while(|c| fits(n, c)).count()])
            };
            to.iter().map(run).collect()
        }
        // The others set those here to their initial values.
        _ => Vec::new(),
    };
    for (i, name) in to.iter().enumerate() {
        let part = parts.get(i).copied().flatten().filter(|p| !p.is_empty());
        let Some(p) = part else {
            style.keep(name, None);
            continue;
        };
        apply(style, name, p, length);
    }
}

fn is_image(c: &Component) -> bool {
    matches!(c, Component::Function { name, .. }
        if !crate::calc::is_math_fn(name) && !name.eq_ignore_ascii_case("symbols"))
}

/// The image of each layer of `background` or `mask`, when one is not a `url()`.
fn image_layers(comps: &[Component]) -> Option<Vec<Component>> {
    let drawn = |c: &Component| is_image(c) && !matches!(c, Component::Function { name, .. } if name.eq_ignore_ascii_case("url"));
    if !comps.iter().any(drawn) {
        return None;
    }
    let none = Component::Keyword("none".into());
    let of = |l: &[Component]| l.iter().find(|c| is_image(c)).unwrap_or(&none).clone();
    let layers = comps.split(|c| *c == Component::Comma).map(of);
    Some(layers.flat_map(|i| [Component::Comma, i]).skip(1).collect())
}

/// `comps` as the computed value of `name`; `None`: not one of it.
fn value(
    kind: &Kind,
    name: &str,
    comps: &[Component],
    length: &dyn Fn(&[Component]) -> Option<Length>,
) -> Option<String> {
    let one = |words: &[&str]| match comps {
        [Component::Keyword(k)] => Some(k.to_ascii_lowercase()).filter(|k| words.contains(&&**k)),
        _ => None,
    };
    let len = || length(comps).filter(|l| !matches!(l, Length::Auto | Length::Content(_))).map(|l| length_text(&l));
    match kind {
        _ if comps.is_empty() => None,
        Words(words) => one(words),
        // (A math function may end below 0, which no `scroll-padding` does.)
        LengthOr(words) => one(words).or_else(|| len().map(|v| if v.starts_with('-') { "0px".into() } else { v })),
        Length => len(),
        Color => match comps {
            [Component::Color(c)] => Some(color(*c)),
            _ => None,
        },
        Number => match comps {
            [Component::Number(n)] => Some(num(*n)),
            [Component::Dimension { value, unit }] if unit == "%" => Some(num(value / 100.0)),
            _ => None,
        },
        Names | Any => {
            let escaped = |c: &Component| match c {
                Component::Keyword(k) => Component::Keyword(starfish_css::escape_ident(k)),
                c => c.clone(),
            };
            let v = match name.starts_with("view-transition-") {
                true => text(&comps.iter().map(escaped).collect::<Vec<_>>(), true, length), // E234-M3
                false => text(comps, matches!(kind, Names), length),
            };
            // The words that go without saying.
            let v = match name {
                // (`filled` and `open` alone: the shape goes with the writing mode.)
                "text-emphasis-style" if v != "filled" => v.replace("filled", "").trim().into(),
                // E234-M3
                "view-transition-name" if ["match-element", "auto", "none"].iter().any(|w| v.eq_ignore_ascii_case(w)) => v.to_ascii_lowercase(),
                _ => v,
            };
            (crate::grammar::check(name, &v) != Some(false)).then_some(v)
        }
        Image => {
            // (`attr()` is no URL.)
            if comps.iter().any(|c| matches!(c, Component::Function { raw_args, .. } if raw_args.to_ascii_lowercase().contains("attr("))) {
                return None;
            }
            let one = |l: &[Component]| matches!(l, [c] if is_image(c) || matches!(c, Component::Keyword(k) if k.eq_ignore_ascii_case("none")));
            // E215-M7
            let valid = |c: &Component| match c {
                Component::Function { name, raw_args } => crate::images::computed(&format!("{name}({raw_args})")).is_some(),
                _ => true,
            };
            let ok = comps.iter().all(valid) && comps.split(|c| *c == Component::Comma).all(one);
            ok.then(|| text(comps, false, length))
        }
        TextLine => {
            let v = len().unwrap_or_else(|| text(comps, false, length));
            crate::text_lines::specified(name, &v).flatten()
        }
        Align => {
            let v = text(comps, false, length);
            let v = if v == "first baseline" { "baseline".into() } else { v };
            (crate::grammar::check(name, &v) == Some(true)).then_some(v)
        }
    }
}

/// `comps` as CSS text with computed values.
fn text(comps: &[Component], names: bool, length: &dyn Fn(&[Component]) -> Option<Length>) -> String {
    let mut out = String::new();
    for c in comps {
        let one = match c {
            Component::Comma => {
                out.push(',');
                continue;
            }
            Component::Keyword(k) if names || k.starts_with("--") => k.clone(),
            Component::Keyword(k) => k.to_ascii_lowercase(),
            Component::Raw(k) => k.clone(),
            Component::Number(n) => num(*n),
            Component::Color(c) => color(*c),
            Component::Str(s) => quoted(s),
            Component::Dimension { value, unit } => match (&*unit.to_ascii_lowercase(), length(std::slice::from_ref(c))) {
                (_, Some(l)) => length_text(&l),
                ("ms", _) => num(value / 1000.0) + "s",
                ("rad", _) => degrees(*value),
                ("turn", _) => num(value * 360.0) + "deg",
                ("grad", _) => num(value * 0.9) + "deg",
                (u, _) => num(*value) + u,
            },
            Component::Function { name, raw_args } => {
                let math = crate::calc::is_math_fn(name).then(|| length(std::slice::from_ref(c))).flatten();
                match math {
                    Some(l) => length_text(&l),
                    None if name.eq_ignore_ascii_case("url") => {
                        format!("url({})", quoted(raw_args.trim().trim_matches(['"', '\''])))
                    }
                    None if crate::calc::is_math_fn(name) => format!("{name}({raw_args})"),
                    None => {
                        // E215-M7
                        let whole = format!("{}({raw_args})", name.to_ascii_lowercase());
                        let whole = crate::images::computed(&whole).unwrap_or(whole);
                        let (name, args) = whole.split_once('(').expect("a function");
                        let args = starfish_css::parse_component_values(args.strip_suffix(')').unwrap_or(args));
                        format!("{name}({})", text(&args, names, length))
                    }
                }
            }
        };
        if !out.is_empty() {
            out.push(' ');
        }
        out += &one;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::serialize::value as computed;
    use crate::LengthPct;

    #[test]
    fn by_name() {
        assert!(PROPS.is_sorted_by(|a, b| a.0 < b.0));
    }

    /// The style of the `<p>` of `<div><p>`.
    fn style(css: &str) -> ComputedStyle {
        let doc = starfish_html::parse("<div><p>x</p></div>");
        let styled = crate::style_tree(&doc, &[starfish_css::parse_stylesheet(css)]);
        let mut at = vec![doc.root()];
        while let Some(n) = at.pop() {
            if doc.tag_name(n) == Some("p") {
                return styled.get(n).unwrap().clone();
            }
            at.extend(doc.children(n));
        }
        panic!("no p");
    }

    /// What `getComputedStyle` says of it.
    fn p(css: &str, names: &[&str]) -> Vec<String> {
        let c = style(css);
        names.iter().map(|n| computed(&c, None, n).unwrap()).collect()
    }

    #[test]
    fn declared_values_are_given_back() {
        let css = "p { font-size: 10px; scroll-padding: 1em 5%; scroll-margin-inline: 3px; overscroll-behavior-x: NONE;\
                   mask-image: linear-gradient(to left, red 1em, blue); scroll-snap-type: x mandatory;\
                   overscroll-behavior-y: contain; overscroll-behavior-x: nonsense; border-image: url(a.png) 3 }";
        assert_eq!(
            p(css, &["scroll-padding", "scroll-margin-left", "overscroll-behavior-x", "mask-image", "scroll-snap-type",
                     "overscroll-behavior-y", "border-image-source"]),
            ["10px 5%", "3px", "none", "linear-gradient(to left, rgb(255, 0, 0) 10px, rgb(0, 0, 255))",
             "x mandatory", "contain", "url(\"a.png\")"],
        );
        // Inherited or not; the keywords; a shorthand sets it back.
        let css = "div { color-scheme: light dark; overscroll-behavior-x: none; scroll-behavior: smooth }\
                   p { scroll-behavior: inherit; align-items: last baseline; justify-items: left; justify-self: start }";
        assert_eq!(
            p(css, &["color-scheme", "overscroll-behavior-x", "scroll-behavior", "align-items", "justify-items"]),
            ["light dark", "auto", "smooth", "last baseline", "left"],
        );
        let css = "div { color-scheme: dark } p { color-scheme: initial; align-items: last baseline;\
                   place-items: safe end center; mask-image: url(a); mask: none }";
        assert_eq!(p(css, &["color-scheme", "align-items", "justify-items", "mask-image"]), ["normal", "safe end", "center", "none"]);
    }

    #[test]
    fn images_and_the_values_of_the_engine() {
        let css = "p { background: no-repeat linear-gradient(red, blue), url(a.png); list-style: none inside }\
                   div { border-image: radial-gradient(red, blue) 3 fill / 2px 1; mask-size: 1px; clip: rect(1px 2px auto 4px);\
                         list-style-image: linear-gradient(red, blue); font-variation-settings: 'wght' 1, 'opsz' 2, 'wght' 3 }";
        assert_eq!(
            p(css, &["background-image", "list-style-image", "font-variation-settings"]),
            ["linear-gradient(rgb(255, 0, 0), rgb(0, 0, 255)), url(\"a.png\")", "none", "\"opsz\" 2, \"wght\" 3"],
        );
        let css = css.replace("div {", "p {");
        assert_eq!(
            p(&css, &["border-image-source", "border-image-slice", "border-image-width", "mask-size", "clip"]),
            ["radial-gradient(rgb(255, 0, 0), rgb(0, 0, 255))", "3 fill", "2px 1", "1px auto", "rect(1px, 2px, auto, 4px)"],
        );
        assert_eq!(p("p { background: linear-gradient(red, blue); background: red }", &["background-image"]), ["none"]);
    }

    #[test]
    fn white_space_and_the_numbers_of_lengths() {
        let ws = |css: &str| p(css, &["white-space", "white-space-collapse", "text-wrap-mode"]).join(" / ");
        assert_eq!(ws("p { white-space-collapse: preserve }"), "pre-wrap / preserve / wrap");
        assert_eq!(ws("p { white-space: nowrap; white-space-collapse: preserve }"), "pre / preserve / nowrap");
        assert_eq!(ws("p { white-space: pre; text-wrap: wrap }"), "pre-wrap / preserve / wrap");
        assert_eq!(ws("div { text-wrap: nowrap } p { white-space: normal }"), "normal / collapse / wrap");
        assert_eq!(ws("p { white-space: nowrap preserve-breaks }"), "preserve-breaks nowrap / preserve-breaks / nowrap");
        assert_eq!(ws("p { white-space: preserve collapse }"), "normal / collapse / wrap");
        let css = "p { order: calc(10 + sign(20rem - 20px) * 5); row-gap: calc(1px - 1em); tab-size: calc(1px - 1em) }";
        assert_eq!(p(css, &["order", "row-gap", "tab-size"]), ["15", "0px", "0px"]);
        let css = "div { white-space: nowrap } p { text-wrap: initial; white-space-collapse: inherit; z-index: clamp(-1, 1 / sign(-0), 1) }";
        assert_eq!(p(css, &["white-space", "z-index"]), ["normal", "-1"]);
        assert_eq!(p("p { order: 3; order: calc(1 / 0); border-image: url(a) 7% }", &["order", "border-image-slice"]), ["3", "7%"]);
        let css = "p { mask: url(a) 1px 2px; mask-mode: luminance; mask-position: 3px 4px }";
        assert_eq!(p(&format!("{css} p {{ mask-position: initial }}"), &["mask-position", "mask-mode"]), ["0% 0%", "luminance"]);
        assert_eq!(p(&format!("{css} p {{ mask: url(b) }}"), &["mask-position", "mask-mode"]), ["0% 0%", "match-source"]);
        let c = style("div { mask: url(a) 1px 2px } p { mask-image: inherit }");
        assert_eq!(c.mask[0].layer.position, (LengthPct::Percent(0.0), LengthPct::Percent(0.0)));
        assert_eq!(p("p { animation-name: \"a b\" }", &["animation-name"]), ["a b"]);
    }

    #[test]
    fn supports_does_not_ask_these() {
        assert!(!crate::supports_text("(animation-range-start: cover)"));
        assert_ne!(crate::declaration_valid("animation-range-start", "cover"), Some(true));
    }
}
