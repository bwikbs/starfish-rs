//! E228-M1: what the `syntax` of a registered custom property takes, what its values compute
//! to and how they turn into each other (CSS Properties and Values API 1 §2, §5). A value is
//! worked on as text; colours, images and transforms are those of the properties that take them.

use std::cell::RefCell;
use std::collections::HashMap;

use starfish_css::{math_types, parse_component_values, parse_stylesheet, split_ws_top, Component};
use starfish_css::tokenizer::{Token, Tokenizer};

use crate::properties::{apply_declaration, EmContext};
use crate::shorthands::commas;
use crate::{serialize, ComputedStyle};

/// The data types there are (§5.1).
const TYPES: [&str; 15] = [
    "length", "number", "percentage", "length-percentage", "string", "color", "image", "url", "integer", "angle",
    "time", "resolution", "transform-function", "transform-list", "custom-ident",
];

#[derive(Debug, Clone, PartialEq)]
enum Kind {
    Type(&'static str),
    Ident(String),
}

#[derive(Debug, Clone, PartialEq)]
struct Part {
    kind: Kind,
    /// What is between the values of a list: `' '` or `','`.
    list: Option<char>,
}

/// A parsed `syntax`; with no parts it is `*`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Syntax(Vec<Part>);

fn reserved(ident: &str) -> bool {
    ["initial", "inherit", "unset", "revert", "revert-layer", "revert-rule", "default"].iter().any(|k| ident.eq_ignore_ascii_case(k))
}

fn tokens(s: &str) -> Vec<Token> {
    let mut tz = Tokenizer::new(s);
    std::iter::from_fn(|| Some(tz.next_token()).filter(|t| *t != Token::Eof)).collect()
}

/// The one identifier that `s` is.
fn ident(s: &str) -> Option<String> {
    match &tokens(s)[..] {
        [Token::Ident(i)] => Some(i.clone()),
        _ => None,
    }
}

impl Syntax {
    pub fn parse(s: &str) -> Option<Syntax> {
        let space = [' ', '\t', '\n', '\r', '\x0c'];
        if s.trim_matches(space) == "*" {
            return Some(Syntax::default());
        }
        let part = |p: &str| {
            let p = p.trim_matches(space);
            let list = match p.chars().last()? {
                '+' => Some(' '),
                '#' => Some(','),
                _ => None,
            };
            let p = &p[..p.len() - usize::from(list.is_some())];
            let kind = match p.strip_prefix('<') {
                Some(t) => Kind::Type(TYPES.iter().find(|n| t.strip_suffix('>') == Some(n))?),
                None => Kind::Ident(ident(p).filter(|i| !reserved(i))?),
            };
            (list.is_none() || kind != Kind::Type("transform-list")).then_some(Part { kind, list })
        };
        s.split('|').map(part).collect::<Option<_>>().map(Syntax)
    }

    pub fn universal(&self) -> bool {
        self.0.is_empty()
    }

    /// The computed value of `value` and the values it is a list of, with their type; `None` if
    /// the syntax does not take it.
    fn read(&self, value: &str, style: &ComputedStyle, ctx: EmContext<'_>) -> Option<(Vec<String>, &Part)> {
        self.0.iter().find_map(|p| {
            let items = match p.list {
                _ if p.kind == Kind::Type("transform-list") => split_ws_top(value),
                Some(',') => commas(value),
                Some(_) => split_ws_top(value),
                None => vec![value],
            };
            let one = |v: &&str| compute(&p.kind, v.trim(), style, ctx);
            let all = items.iter().map(one).collect::<Option<Vec<_>>>()?;
            (!all.is_empty()).then_some((all, p))
        })
    }

    /// What `value`, with no `var()` in it, computes to in an element with this style.
    pub(crate) fn compute(&self, value: &str, style: &ComputedStyle, ctx: EmContext<'_>) -> Option<String> {
        // shortcut: an `attr()` stays, and is not looked at; compute it when custom properties
        // have what it stands for.
        if self.universal() || value.contains("attr(") {
            return Some(value.into());
        }
        let (items, part) = self.read(value.trim(), style, ctx)?;
        Some(items.join(part.between()))
    }

    /// `a` times `wa` and `b` times `wb`, both computed; `None`: they do not turn into each other.
    pub(crate) fn mix(&self, a: &str, b: &str, w: (f32, f32), style: &ComputedStyle, ctx: EmContext<'_>) -> Option<String> {
        let ((x, p), (y, q)) = (self.read(a, style, ctx)?, self.read(b, style, ctx)?);
        let both = (&p.kind, &q.kind);
        let lengths = |k: &Kind| matches!(k, Kind::Type("length" | "percentage" | "length-percentage"));
        let alike = p.list == q.list && (both.0 == both.1 || lengths(both.0) && lengths(both.1) && self.0.iter().any(|p| p.kind == Kind::Type("length-percentage")));
        let Kind::Type(kind) = p.kind else { return None };
        let (mut x, mut y) = (x, y);
        if kind == "transform-list" {
            for i in x.len().min(y.len())..x.len().max(y.len()) {
                let none = nothing(if x.len() > i { &x[i] } else { &y[i] })?;
                if x.len() > i { y.push(none) } else { x.push(none) }
            }
        }
        if alike && kind.starts_with("transform") && !same_functions(&x, &y) {
            return crate::animate::mix_transforms(a, b, w, style, ctx);
        }
        if !alike || x.len() != y.len() || matches!(kind, "string" | "image" | "url" | "custom-ident") {
            return None;
        }
        let one = |(a, b): (&String, &String)| {
            let mixed = crate::animate::mix_registered(a, b, w)?;
            Some(if kind == "integer" { serialize::num((mixed.parse::<f32>().ok()? + 0.5).floor()) } else { mixed })
        };
        let all = x.iter().zip(&y).map(one).collect::<Option<Vec<_>>>();
        all.map(|all| all.join(p.between()))
    }

    /// `b` added to `a`, both computed; `sum`: accumulated.
    pub(crate) fn add(&self, a: &str, b: &str, sum: bool, style: &ComputedStyle, ctx: EmContext<'_>) -> Option<String> {
        if !sum && self.0.iter().any(|p| p.kind == Kind::Type("transform-list")) {
            return Some(format!("{a} {b}"));
        }
        let both = self.mix(a, b, (1.0, 1.0), style, ctx)?;
        // (What a `scale()` adds is the difference to 1.)
        let one = |f: &str| {
            let args = f.strip_prefix("scale").and_then(|f| f.strip_suffix(')')).and_then(|f| f.split_once('('));
            let Some((kind, args)) = args else { return f.to_string() };
            let less = |n: &str| n.trim().parse::<f32>().map_or(n.to_string(), |n| serialize::num(n - 1.0));
            format!("scale{kind}({})", args.split(',').map(less).collect::<Vec<_>>().join(", "))
        };
        Some(if both.contains("scale") { split_ws_top(&both).into_iter().map(one).collect::<Vec<_>>().join(" ") } else { both })
    }
}

impl Part {
    fn between(&self) -> &'static str {
        if self.list == Some(',') { ", " } else { " " }
    }
}

/// The function of `f` that does nothing.
fn nothing(f: &str) -> Option<String> {
    if f.starts_with("scale") {
        let (name, args) = f.split_once('(')?;
        return Some(format!("{name}({})", vec!["1"; args.split(',').count()].join(", ")));
    }
    crate::animate::mix_registered(f, f, (0.0, 0.0))
}

fn same_functions(x: &[String], y: &[String]) -> bool {
    let name = |f: &String| f.split('(').next().map(str::to_string);
    x.len() == y.len() && x.iter().zip(y).all(|(a, b)| name(a) == name(b) && !a.starts_with("matrix"))
}

/// `v` of a type, computed.
fn compute(kind: &Kind, v: &str, style: &ComputedStyle, ctx: EmContext<'_>) -> Option<String> {
    let t = match kind {
        Kind::Ident(i) => return ident(v).filter(|v| v == i),
        Kind::Type(t) => *t,
    };
    match t {
        "custom-ident" => ident(v).filter(|i| !reserved(i)),
        "string" => matches!(&tokens(v)[..], [Token::Str(_)]).then(|| serialize::components(&parse_component_values(v))),
        "length" | "percentage" | "length-percentage" => length(v, style, ctx).filter(|l| match t {
            "length" => !l.contains('%'),
            "percentage" => l.ends_with('%') && !v.trim_start_matches(['+', '-']).eq("0"),
            _ => true,
        }),
        "number" | "integer" => {
            let n = number(v, style, ctx)?;
            let plain = v.bytes().all(|b| b.is_ascii_digit() || b"+-".contains(&b));
            match t {
                "integer" if !v.contains('(') => plain.then(|| serialize::num(n)),
                "integer" => Some(serialize::num((n + 0.5).floor())),
                _ => Some(serialize::num(n)),
            }
        }
        "angle" | "time" | "resolution" => measure(t, v),
        "color" => {
            let plain = |c: &Component| matches!(c, Component::Color(_)) || matches!(c, Component::Keyword(k) if k.eq_ignore_ascii_case("currentcolor"));
            let comps = parse_component_values(v);
            if let ([Component::Color(c)], false) = (&comps[..], style.dark) {
                return Some(serialize::color(*c));
            }
            let color = match &comps[..] {
                [Component::Function { .. }] => crate::declaration_valid("background-color", v) != Some(false),
                [c] => plain(c) || crate::declaration_valid("background-color", v) == Some(true),
                _ => false,
            };
            if !color {
                return None;
            }
            // `currentcolor` is the element's own here, which `color` would take from its parent.
            through("background-color", v, style, ctx)
        }
        "url" => match &parse_component_values(v)[..] {
            [Component::Function { name, .. }] if matches!(&*name.to_ascii_lowercase(), "url" | "src") => through("background-image", v, style, ctx),
            _ => None,
        },
        "image" => {
            let one = matches!(&parse_component_values(v)[..], [Component::Function { .. }]);
            (one && crate::declaration_valid("background-image", v) != Some(false)).then(|| through("background-image", v, style, ctx))?
        }
        "transform-function" | "transform-list" => transform(v, style, ctx),
        _ => None,
    }
}

/// `v` as the computed value of `prop`, which takes it.
fn through(prop: &str, v: &str, style: &ComputedStyle, ctx: EmContext<'_>) -> Option<String> {
    let sheet = parse_stylesheet(&format!("*{{{prop}:{v}"));
    let decl = sheet.rules.first()?.declarations.first()?;
    let mut probe = style.clone();
    apply_declaration(&mut probe, decl, ctx, &Default::default());
    serialize::value(&probe, None, prop)
}

/// A `<length-percentage>`.
fn length(v: &str, style: &ComputedStyle, ctx: EmContext<'_>) -> Option<String> {
    let comps = parse_component_values(v);
    let math = matches!(&comps[..], [Component::Function { name, .. }] if crate::calc::is_math_fn(name));
    // (A number is none, but `0`.)
    if math && (number(v, style, ctx).is_some() || math_types(v)?.iter().any(|(t, p)| !matches!(*t, "length" | "percent") && !p)) {
        return None;
    }
    if !math && !matches!(&comps[..], [Component::Dimension { .. }]) && !matches!(&comps[..], [Component::Number(n)] if *n == 0.0) {
        return None;
    }
    let l = crate::properties::as_length(&comps, style.font_size, ctx.root_font_size, ctx.viewport)?;
    Some(serialize::length(&l))
}

fn number(v: &str, style: &ComputedStyle, ctx: EmContext<'_>) -> Option<f32> {
    match &parse_component_values(v)[..] {
        [Component::Number(n)] => Some(*n),
        [Component::Function { name, raw_args }] if crate::calc::is_math_fn(name) => {
            crate::calc::eval_number(name, raw_args, style.font_size, ctx.root_font_size, ctx.viewport)
        }
        _ => None,
    }
}

/// In the canonical unit of `kind`.
// shortcut: a math function but `calc()`, `min()`, `max()` and `clamp()` is not read here
// (`mod(40deg, 30deg)`); upgrade with `serialize_specified_math`.
fn measure(kind: &str, v: &str) -> Option<String> {
    let [Component::Dimension { .. } | Component::Function { .. }] = &parse_component_values(v)[..] else { return None };
    let sum = if v.ends_with(')') { v.to_string() } else { format!("calc({v})") };
    if !matches!(&math_types(&sum)?[..], [(t, false)] if *t == kind) {
        return None;
    }
    let out = starfish_css::serialize_specified_math(&sum)?;
    let out = out.strip_prefix("calc(")?.strip_suffix(')')?.to_string();
    let unit = out.trim_start_matches(|c: char| c.is_ascii_digit() || "+-.".contains(c)).to_string();
    let n: f32 = out[..out.len() - unit.len()].parse().ok()?;
    (kind != "resolution" || n >= 0.0).then(|| serialize::num(n) + &unit)
}

/// One transform function, its arguments computed.
fn transform(v: &str, style: &ComputedStyle, ctx: EmContext<'_>) -> Option<String> {
    let [Component::Function { name, raw_args }] = &parse_component_values(v)[..] else { return None };
    if crate::declaration_valid("transform", v) != Some(true) {
        return None;
    }
    const NAMES: [&str; 9] =
        ["translateX", "translateY", "translateZ", "scaleX", "scaleY", "scaleZ", "rotateX", "rotateY", "rotateZ"];
    let lower = name.to_ascii_lowercase();
    let lower = NAMES.iter().find(|n| n.eq_ignore_ascii_case(&lower)).map_or(lower, |n| n.to_string());
    let lower = match &*lower {
        "skewx" => "skewX".into(),
        "skewy" => "skewY".into(),
        _ => lower,
    };
    let turns = lower.starts_with("rotate") || lower.starts_with("skew");
    let moves = lower.starts_with("translate") || lower == "perspective";
    let arg = |a: &str| {
        let a = a.trim();
        let n = || number(a, style, ctx).map(serialize::num);
        let px = || length(a, style, ctx).filter(|_| moves);
        let deg = || measure("angle", a).or_else(|| (turns && a == "0").then(|| "0deg".into()));
        px().or_else(n).or_else(deg).unwrap_or_else(|| a.into())
    };
    let args: Vec<_> = commas(raw_args).into_iter().map(arg).collect();
    Some(format!("{lower}({})", args.join(", ")))
}

thread_local! {
    static KNOWN: RefCell<HashMap<(String, Option<String>), Option<Syntax>>> = RefCell::default();
}

/// The syntax of a registration, if it is valid with this initial value (§2.1, §3).
pub fn registration(syntax: &str, initial: Option<&str>) -> Option<Syntax> {
    KNOWN.with_borrow_mut(|known| {
        // shortcut: all of them are dropped at once; keep the latest when a page makes so many.
        if known.len() > 4096 {
            known.clear();
        }
        let read = || {
            let parsed = Syntax::parse(syntax)?;
            let valid = initial.map_or(parsed.universal(), |v| initial_valid(&parsed, v));
            valid.then_some(parsed)
        };
        known.entry((syntax.into(), initial.map(Into::into))).or_insert_with(read).clone()
    })
}

/// Whether `value` can be the initial one of a property with this syntax (§3.3): one that is
/// the same in every element.
fn initial_valid(syntax: &Syntax, value: &str) -> bool {
    let mut open = Vec::new();
    let mut first = Vec::new();
    for t in tokens(value) {
        match &t {
            Token::LeftParen => open.push(Token::RightParen),
            Token::LeftBracket => open.push(Token::RightBracket),
            Token::LeftBrace => open.push(Token::RightBrace),
            Token::Function(f) if ["var", "env", "attr"].iter().any(|n| f.eq_ignore_ascii_case(n)) => return false,
            Token::Function(_) => open.push(Token::RightParen),
            Token::RightParen | Token::RightBracket | Token::RightBrace if open.pop().as_ref() != Some(&t) => return false,
            Token::BadUrl => return false,
            Token::Semicolon | Token::Delim('!') if open.is_empty() => return false,
            Token::Dimension { unit, .. } if !syntax.universal() && relative_to_font(unit) => return false,
            _ => {}
        }
        first.push(t);
    }
    first.retain(|t| *t != Token::Whitespace);
    if matches!(&first[..], [Token::Ident(i)] if reserved(i) && !i.eq_ignore_ascii_case("default")) {
        return false;
    }
    let broken = |q: char| value.contains('\n') && value.contains(q); // (a string does not go on)
    if syntax.universal() {
        return !broken('"') && !broken('\'');
    }
    let none = crate::CounterStyles::default();
    let ctx = EmContext { parent_font_size: 16.0, root_font_size: 16.0, viewport: crate::Viewport::default(), counter_styles: &none };
    syntax.compute(&plain(value), &ComputedStyle::initial(), ctx).is_some()
}

/// `value` without comments, its blocks closed.
pub(crate) fn plain(value: &str) -> String {
    let sheet = parse_stylesheet(&format!("*{{--x:{value}"));
    let decl = sheet.rules.first().and_then(|r| r.declarations.first());
    decl.map_or_else(|| value.trim().to_string(), |d| d.value.raw.clone())
}

fn relative_to_font(unit: &str) -> bool {
    const UNITS: [&str; 12] = ["em", "rem", "ex", "rex", "cap", "rcap", "ch", "rch", "ic", "ric", "lh", "rlh"];
    UNITS.contains(&unit)
}

/// Whether a value is in units of the font of the element (`line`: of its `line-height`).
pub(crate) fn of_font(value: &str, line: bool, root: bool) -> bool {
    tokens(value).iter().any(|t| match t {
        Token::Dimension { unit, .. } => match &**unit {
            "lh" => line,
            "rlh" => line && root,
            u if u.starts_with('r') => !line && root && relative_to_font(u),
            u => !line && relative_to_font(u),
        },
        _ => false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn syntaxes_and_their_initial_values() {
        let valid = |s: &str, v: &str| Syntax::parse(s).is_some_and(|s| initial_valid(&s, v));
        for (s, v) in [
            ("*", "a"), ("*", ":> hello"), ("<length>+ | <color>#", "red, blue"), ("yellow", "yellow"), ("--foo+", "--foo --foo"),
            ("<integer>", "calc(3.1415)"), ("<transform-list>", "scale(2) rotate(90deg)"), ("<url>", "url(a)"), ("<length>", "0"),
            ("<string>", "'foo bar"), ("<resolution>", "3dPpX"), ("banan\\61", "banana"), ("<length-percentage>", "calc(-11px + 10.4%)"),
        ] {
            assert!(valid(s, v), "{s} {v}");
        }
        for (s, v) in [
            ("<Number>", "10"), ("<transform-list>+", "scale(2)"), ("<length>++", "1px"), ("a b", "a b"), ("*|a", "a"), ("", "a"),
            ("initial", "initial"), ("*", "([)]"), ("*", "var(--a)"), ("<length>", "10em"), ("<length>", "10%"), ("<integer>", "1.0"),
            ("<percentage>", "0"), ("<angle>", "0"), ("<image>", "none"), ("<color>", "fancy"), ("a", "A"), ("<custom-ident>+", "a default"),
        ] {
            assert!(!valid(s, v), "{s} {v}");
        }
    }
}
