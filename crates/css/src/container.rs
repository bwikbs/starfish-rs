//! E204-M2: the prelude of `@container` (CSS Conditional 5 §4): names, `and`, `or`,
//! `not`, size features and `style()`. The values are kept as text: what they are
//! depends on the container (its font size, its custom properties).

use std::fmt;

use crate::model::Component;

/// One of the conditions of a `@container`, which stand between commas.
#[derive(Debug, Clone, PartialEq)]
pub struct ContainerQuery {
    /// The name, and as it is written.
    pub name: Option<(String, String)>,
    /// `None`: any container of that name.
    pub condition: Option<ContainerCondition>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ContainerCondition {
    Not(Box<ContainerCondition>),
    All(Vec<ContainerCondition>),
    Any(Vec<ContainerCondition>),
    /// Parentheses around a condition.
    Group(Box<ContainerCondition>),
    /// `(width > 10px)`
    Size(ContainerFeature),
    /// `(--x: 1)` in a `style()`.
    Style(ContainerFeature),
    /// `style(…)` around one feature (without parentheses of its own) or a condition.
    StyleFunction(Box<ContainerCondition>),
    /// What is not known, as it is written: nothing it is in ever holds.
    Unknown(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Comparison {
    /// `a: b`
    Is,
    Equal,
    Less,
    LessEqual,
    Greater,
    GreaterEqual,
}

/// `a`, `a: b`, `a < b` or `a < b < c`.
#[derive(Debug, Clone, PartialEq)]
pub struct ContainerFeature {
    pub terms: Vec<String>,
    /// What is between those.
    pub ops: Vec<Comparison>,
}

/// More parentheses in each other than any page has.
const DEEPEST: u32 = 32;

/// The conditions of a prelude; `None`: it is invalid.
pub fn parse_container_queries(text: &str) -> Option<Vec<ContainerQuery>> {
    let mut lists = vec![Vec::new()];
    for item in items(text)? {
        match item {
            Item::Comma => lists.push(Vec::new()),
            item => lists.last_mut()?.push(item),
        }
    }
    lists.iter().map(|l| query(l)).collect()
}

fn query(items: &[Item]) -> Option<ContainerQuery> {
    let name = match items.first()? {
        Item::Word(w) if !w.eq_ignore_ascii_case("not") => Some((container_name(w)?, w.to_string())),
        _ => None,
    };
    let rest = &items[usize::from(name.is_some())..];
    let condition = if rest.is_empty() { None } else { Some(condition(rest, false, 0)?) };
    Some(ContainerQuery { name, condition })
}

/// The name that `word` is, if it can be one.
pub fn container_name(word: &str) -> Option<String> {
    let comps = crate::parse_component_values(word);
    let [Component::Keyword(name)] = &comps[..] else { return None };
    let reserved = ["none", "and", "or", "not", "default", "initial", "inherit", "unset", "revert", "revert-layer", "revert-rule"];
    (!reserved.iter().any(|r| name.eq_ignore_ascii_case(r))).then(|| name.clone())
}

enum Item<'a> {
    Word(&'a str),
    /// The name of a function (empty for parentheses), its arguments, and all of it.
    Block(&'a str, &'a str, &'a str),
    Comma,
}

/// The index past the block or the string that starts at `i`, if one does.
fn skip(text: &str, i: usize) -> Option<usize> {
    let b = text.as_bytes();
    let mut open = Vec::new();
    let mut at = i;
    loop {
        match *b.get(at)? {
            b'\\' => at += 1,
            q @ (b'"' | b'\'') => {
                at += 1;
                while *b.get(at)? != q {
                    at += if b[at] == b'\\' { 2 } else { 1 };
                }
            }
            b'(' => open.push(b')'),
            b'[' => open.push(b']'),
            b'{' => open.push(b'}'),
            c @ (b')' | b']' | b'}') if open.pop() != Some(c) => return None,
            _ => {}
        }
        at += 1;
        if open.is_empty() {
            return (at <= b.len()).then_some(at);
        }
    }
}

fn items(text: &str) -> Option<Vec<Item<'_>>> {
    let b = text.as_bytes();
    let (mut out, mut i) = (Vec::new(), 0);
    while i < b.len() {
        let from = i;
        while i < b.len() && !b[i].is_ascii_whitespace() && b[i] != b',' && b[i] != b'(' {
            i = skip(text, i)?;
        }
        match b.get(i) {
            Some(b'(') => {
                let end = skip(text, i)?;
                out.push(Item::Block(&text[from..i], &text[i + 1..end - 1], &text[from..end]));
                i = end;
                continue;
            }
            _ if i > from => out.push(Item::Word(&text[from..i])),
            Some(b',') => {
                out.push(Item::Comma);
                i += 1;
            }
            _ => i += 1,
        }
    }
    Some(out)
}

/// `not x`, `x and y …`, `x or y …` or `x`; `style`: in a `style()`.
fn condition(items: &[Item], style: bool, deep: u32) -> Option<ContainerCondition> {
    let word = |i: &Item, w: &str| matches!(i, Item::Word(x) if x.eq_ignore_ascii_case(w));
    let one = |i: &Item| match i {
        Item::Block(name, inner, all) => Some(block(name, inner, all, style, deep + 1)),
        _ => None,
    };
    match items {
        [x] => one(x),
        [not, x] if word(not, "not") => Some(ContainerCondition::Not(Box::new(one(x)?))),
        [first, op, ..] if items.len() % 2 == 1 => {
            let and = word(op, "and");
            let same = |pair: &[Item]| word(&pair[0], if and { "and" } else { "or" });
            let mut all = vec![one(first)?];
            for pair in items[1..].chunks(2) {
                all.push(one(&pair[1]).filter(|_| same(pair))?);
            }
            Some(if and { ContainerCondition::All(all) } else { ContainerCondition::Any(all) })
        }
        _ => None,
    }
}

/// A function, or parentheses.
fn block(name: &str, inner: &str, all: &str, style: bool, deep: u32) -> ContainerCondition {
    let unknown = || ContainerCondition::Unknown(all.to_string());
    if deep > DEEPEST {
        return unknown();
    }
    let nested = |style: bool| {
        let items = items(inner)?;
        let is_condition = match items.first()? {
            Item::Word(w) => w.eq_ignore_ascii_case("not"),
            // (`calc(1px) < 2px` is a feature.)
            Item::Block(name, ..) => name.is_empty() || !style,
            Item::Comma => false,
        };
        condition(&items, style, deep).filter(|_| is_condition)
    };
    if name.is_empty() {
        let group = |c| ContainerCondition::Group(Box::new(c));
        let feature = || match style {
            true => style_feature(inner).map(ContainerCondition::Style),
            false => size_feature(inner).map(ContainerCondition::Size),
        };
        return nested(style).map(group).or_else(feature).unwrap_or_else(unknown);
    }
    if style || !name.eq_ignore_ascii_case("style") {
        return unknown();
    }
    let feature = || style_feature(inner).map(ContainerCondition::Style);
    let inside = nested(true).or_else(feature);
    inside.map_or_else(unknown, |c| ContainerCondition::StyleFunction(Box::new(c)))
}

/// The terms of a range, with what is between them.
fn range(text: &str) -> Option<ContainerFeature> {
    use Comparison::*;
    let b = text.as_bytes();
    let (mut terms, mut ops) = (Vec::new(), Vec::new());
    let (mut i, mut from) = (0, 0);
    while i < b.len() {
        let equal = b.get(i + 1) == Some(&b'=');
        let op = match (b[i], equal) {
            (b'<', true) => LessEqual,
            (b'<', false) => Less,
            (b'>', true) => GreaterEqual,
            (b'>', false) => Greater,
            (b'=', _) => Equal,
            (b'!' | b';' | b':', _) => return None,
            _ => {
                i = skip(text, i)?;
                continue;
            }
        };
        terms.push(text[from..i].trim().to_string());
        ops.push(op);
        i += if matches!(op, LessEqual | GreaterEqual) { 2 } else { 1 };
        from = i;
    }
    terms.push(text[from..].trim().to_string());
    let up = |o: &Comparison| matches!(o, Less | LessEqual);
    let ordered = match &ops[..] {
        [] => false,
        [_] => true,
        [a, b] => !ops.contains(&Equal) && up(a) == up(b),
        _ => false,
    };
    (ordered && terms.iter().all(|t| !t.is_empty())).then_some(ContainerFeature { terms, ops })
}

/// `name: value`
fn declaration(text: &str) -> Option<(&str, &str)> {
    let (name, value) = text.split_once(':')?;
    let mut i = 0;
    while i < value.len() {
        if value.as_bytes()[i] == b';' {
            return None;
        }
        i = skip(value, i)?;
    }
    Some((name.trim(), value.trim()))
}

fn size_feature(text: &str) -> Option<ContainerFeature> {
    let feature = |name: &str| {
        let name = name.to_ascii_lowercase();
        let sizes = ["width", "height", "inline-size", "block-size", "aspect-ratio"];
        (sizes.contains(&name.as_str()) || name == "orientation").then_some(name)
    };
    if let Some(name) = feature(text.trim()) {
        return Some(ContainerFeature { terms: vec![name], ops: Vec::new() });
    }
    if let Some((name, value)) = declaration(text) {
        let lower = name.to_ascii_lowercase();
        let bare = lower.strip_prefix("min-").or(lower.strip_prefix("max-"));
        let ranged = bare.is_none_or(|n| n != "orientation");
        feature(bare.unwrap_or(&lower)).filter(|_| ranged && !value.is_empty())?;
        return Some(ContainerFeature { terms: vec![lower, value.to_string()], ops: vec![Comparison::Is] });
    }
    let mut range = range(text)?;
    let places = if range.terms.len() == 3 { 1..2 } else { 0..2 };
    for i in places {
        if let Some(name) = feature(&range.terms[i]).filter(|n| n != "orientation") {
            range.terms[i] = name;
            return Some(range);
        }
    }
    None
}

fn style_feature(text: &str) -> Option<ContainerFeature> {
    let custom = |name: &str| {
        name.starts_with("--") && matches!(&crate::parse_component_values(name)[..], [Component::Keyword(_)])
    };
    if custom(text.trim()) {
        return Some(ContainerFeature { terms: vec![text.trim().to_string()], ops: Vec::new() });
    }
    if let Some((name, value)) = declaration(text).filter(|d| custom(d.0)) {
        let terms = vec![name.to_string(), value.to_string()];
        return Some(ContainerFeature { terms, ops: vec![Comparison::Is] });
    }
    range(text)
}

impl fmt::Display for ContainerFeature {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(&self.terms[0])?;
        for (op, term) in self.ops.iter().zip(&self.terms[1..]) {
            f.write_str(match op {
                Comparison::Is => ": ",
                Comparison::Equal => " = ",
                Comparison::Less => " < ",
                Comparison::LessEqual => " <= ",
                Comparison::Greater => " > ",
                Comparison::GreaterEqual => " >= ",
            })?;
            f.write_str(term)?;
        }
        Ok(())
    }
}

impl fmt::Display for ContainerCondition {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let list = |f: &mut fmt::Formatter, all: &[ContainerCondition], op: &str| {
            for (i, c) in all.iter().enumerate() {
                write!(f, "{}{c}", if i > 0 { op } else { "" })?;
            }
            Ok(())
        };
        match self {
            ContainerCondition::Not(c) => write!(f, "not {c}"),
            ContainerCondition::All(all) => list(f, all, " and "),
            ContainerCondition::Any(all) => list(f, all, " or "),
            ContainerCondition::Group(c) => write!(f, "({c})"),
            ContainerCondition::Size(x) | ContainerCondition::Style(x) => write!(f, "({x})"),
            ContainerCondition::StyleFunction(c) => match &**c {
                ContainerCondition::Style(x) => write!(f, "style({x})"),
                c => write!(f, "style({c})"),
            },
            ContainerCondition::Unknown(text) => f.write_str(text),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shown(text: &str) -> Option<String> {
        let queries = parse_container_queries(text)?;
        let one = |q: &ContainerQuery| {
            let parts = [q.name.as_ref().map(|n| n.1.clone()), q.condition.as_ref().map(|c| c.to_string())];
            parts.into_iter().flatten().collect::<Vec<_>>().join(" ")
        };
        Some(queries.iter().map(one).collect::<Vec<_>>().join(", "))
    }

    #[test]
    fn preludes() {
        for (text, to) in [
            ("(  wiDTh  )", "(width)"),
            ("(100px>WIDTH>10px)", "(100px > width > 10px)"),
            ("a (min-width:1px)and (height)", "a (min-width: 1px) and (height)"),
            ("(width),(height) ,--foo", "(width), (height), --foo"),
            ("STYLE(--foo:bar)", "style(--foo: bar)"),
            ("style(--foo:)", "style(--foo: )"),
            ("style((((--A) or ((--b))))and (--c:1 2))", "style((((--A) or ((--b)))) and (--c: 1 2))"),
            ("style(not ((--a: b)))", "style(not ((--a: b)))"),
            ("style(calc(1px + 2px) < --x)", "style(calc(1px + 2px) < --x)"),
            ("foo( x )", "foo( x )"),
        ] {
            assert_eq!(shown(text).as_deref(), Some(to), "{text}");
        }
        for text in ["", "(width),", ",(width)", "a b", "none", "not", "1px", "\"a\"", "a (width) and", "(width) and (width) or (width)", "(width", "a\\", "screen and (width)"] {
            assert_eq!(shown(text), None, "{text}");
        }
    }

    #[test]
    fn what_is_not_known() {
        let known = |text: &str| !format!("{:?}", parse_container_queries(text)).contains("Unknown");
        for text in ["(width = 1px)", "(not (width: 1px))", "style(1px < 2px <= 3px)", "(orientation: portrait)"] {
            assert!(known(text), "{text}");
        }
        for text in [
            "(asdf)", "(color)", "size(width)", "(width == 1px)", "(1px = width = 2px)", "(1px < width > 2px)",
            "(1px : width : 2px)", "style(a: b)", "style(style(--a: b))", "style(--a: b;)", "style(< 1px)", "()",
        ] {
            assert!(!known(text), "{text}");
        }
        let deep = |n: usize| format!("{}(width){}", "(".repeat(n), ")".repeat(n));
        assert!(known(&deep(20)) && !known(&deep(5000)));
    }
}
