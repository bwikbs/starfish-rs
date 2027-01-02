//! E236-M1: `@counter-style` (CSS Counter Styles 3 §3): its name and its descriptors.

use crate::tokenizer::{Token, Tokenizer};
use crate::{escape_ident, quoted_string, Declaration};

/// How a style makes text of a number. The symbols are in [`CounterStyleRule`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CounterSystem {
    Cyclic,
    Numeric,
    Alphabetic,
    Symbolic,
    Additive,
    /// With the number of the first symbol.
    Fixed(i64),
    Extends(String),
}

/// One `@counter-style` rule; `None` is a descriptor that is not there.
#[derive(Debug, Clone, PartialEq)]
pub struct CounterStyleRule {
    pub name: String,
    pub system: CounterSystem,
    pub symbols: Vec<String>,
    pub additive_symbols: Vec<(i64, String)>,
    /// What is before and after a negative number.
    pub negative: Option<(String, String)>,
    pub prefix: Option<String>,
    pub suffix: Option<String>,
    /// Empty: `auto`.
    pub range: Option<Vec<(i64, i64)>>,
    pub pad: Option<(i64, String)>,
    pub fallback: Option<String>,
}

/// The names that are there without a rule, which are in any case.
const PREDEFINED: &[&str] = &[
    "decimal", "decimal-leading-zero", "arabic-indic", "armenian", "upper-armenian", "lower-armenian", "bengali",
    "cambodian", "khmer", "cjk-decimal", "devanagari", "georgian", "gujarati", "gurmukhi", "hebrew", "kannada", "lao",
    "malayalam", "mongolian", "myanmar", "oriya", "persian", "lower-roman", "upper-roman", "tamil", "telugu", "thai",
    "tibetan", "lower-alpha", "lower-latin", "upper-alpha", "upper-latin", "lower-greek", "hiragana", "hiragana-iroha",
    "katakana", "katakana-iroha", "disc", "circle", "square", "disclosure-open", "disclosure-closed",
    "cjk-earthly-branch", "cjk-heavenly-stem", "japanese-informal", "japanese-formal", "korean-hangul-formal",
    "korean-hanja-informal", "korean-hanja-formal", "simp-chinese-informal", "simp-chinese-formal",
    "trad-chinese-informal", "trad-chinese-formal", "cjk-ideographic", "ethiopic-numeric",
];

/// The name that `ident` is for a counter style; `None`: it is none.
pub fn counter_style_name(ident: &str) -> Option<String> {
    let lower = ident.to_ascii_lowercase();
    match &*lower {
        "" | "none" | "initial" | "inherit" | "unset" | "default" | "revert" | "revert-layer" | "revert-rule" => None,
        l if PREDEFINED.contains(&l) => Some(lower),
        _ => Some(ident.to_string()),
    }
}

/// The name that `@counter-style <prelude>` defines.
pub fn counter_style_rule_name(prelude: &str) -> Option<String> {
    let [(Token::Ident(ident), _)] = &tokens(prelude)[..] else { return None };
    let fixed = ["decimal", "disc", "square", "circle", "disclosure-open", "disclosure-closed"];
    counter_style_name(ident).filter(|n| !fixed.contains(&&**n))
}

fn tokens(text: &str) -> Vec<(Token, &str)> {
    let mut t = Tokenizer::new(text);
    let mut out = Vec::new();
    loop {
        let start = t.pos();
        match t.next_token() {
            Token::Eof => return out,
            Token::Whitespace => {}
            token => {
                let mut depth = i32::from(matches!(token, Token::Function(_)));
                while depth > 0 {
                    depth += match t.next_token() {
                        Token::Function(_) | Token::LeftParen => 1,
                        Token::RightParen => -1,
                        Token::Eof => break,
                        _ => 0,
                    };
                }
                out.push((token, text[start..t.pos()].trim()));
            }
        }
    }
}

fn integer((token, text): &(Token, &str)) -> Option<i64> {
    match token {
        Token::Number(_) => text.parse().ok(),
        // shortcut: no `sign()` and the like, and no font units; evaluate these in
        // `starfish_style` when a page has one in a descriptor.
        Token::Function(_) => crate::math::number(text).map(|n| (n + 0.5).floor() as i64),
        _ => None,
    }
}

// shortcut: no images, which Chrome does not take either; draw them in a marker when a page
// has one.
fn symbol((token, _): &(Token, &str)) -> Option<String> {
    match token {
        Token::Str(s) => Some(s.clone()),
        // (`none` is a symbol, but no name.)
        Token::Ident(i) if i.eq_ignore_ascii_case("none") || counter_style_name(i).is_some() => Some(i.clone()),
        _ => None,
    }
}

/// `<integer [0,∞]> && <symbol>`
fn weighted(pair: &[(Token, &str)]) -> Option<(i64, String)> {
    let [a, b] = pair else { return None };
    let (n, s) = integer(a).zip(symbol(b)).or_else(|| integer(b).zip(symbol(a)))?;
    // (A calculation out of range is brought into it.)
    let calc = pair.iter().any(|t| matches!(t.0, Token::Function(_)));
    (n >= 0 || calc).then_some((n.max(0), s))
}

fn system(all: &[(Token, &str)]) -> Option<CounterSystem> {
    let (Token::Ident(first), _) = all.first()? else { return None };
    Some(match (&*first.to_ascii_lowercase(), &all[1..]) {
        ("cyclic", []) => CounterSystem::Cyclic,
        ("numeric", []) => CounterSystem::Numeric,
        ("alphabetic", []) => CounterSystem::Alphabetic,
        ("symbolic", []) => CounterSystem::Symbolic,
        ("additive", []) => CounterSystem::Additive,
        ("fixed", []) => CounterSystem::Fixed(1),
        ("fixed", [n]) => CounterSystem::Fixed(integer(n)?),
        ("extends", [(Token::Ident(n), _)]) => CounterSystem::Extends(counter_style_name(n)?),
        _ => return None,
    })
}

impl CounterStyleRule {
    fn new(name: String) -> CounterStyleRule {
        CounterStyleRule {
            name,
            system: CounterSystem::Symbolic,
            symbols: Vec::new(),
            additive_symbols: Vec::new(),
            negative: None,
            prefix: None,
            suffix: None,
            range: None,
            pad: None,
            fallback: None,
        }
    }

    /// Take a descriptor; `None`: it is invalid, and nothing changes.
    fn set(&mut self, name: &str, value: &str) -> Option<()> {
        let all = tokens(value);
        let symbols = || all.iter().map(symbol).collect::<Option<Vec<_>>>().filter(|s| !s.is_empty());
        let one = || symbols().filter(|s| s.len() == 1)?.pop();
        match name {
            "system" => self.system = system(&all)?,
            "symbols" => self.symbols = symbols()?,
            "additive-symbols" => {
                let list = all.split(|t| t.0 == Token::Comma).map(weighted).collect::<Option<Vec<_>>>()?;
                list.windows(2).all(|w| w[0].0 > w[1].0).then_some(())?;
                self.additive_symbols = list;
            }
            "negative" => {
                let mut s = symbols().filter(|s| s.len() <= 2)?.into_iter();
                self.negative = Some((s.next()?, s.next().unwrap_or_default()));
            }
            "prefix" => self.prefix = Some(one()?),
            "suffix" => self.suffix = Some(one()?),
            "range" => {
                let word = |t: &Token, w: &str| matches!(t, Token::Ident(i) if i.eq_ignore_ascii_case(w));
                let auto = matches!(&all[..], [(t, _)] if word(t, "auto"));
                let bound = |t: &(Token, &str), or| if word(&t.0, "infinite") { Some(or) } else { integer(t) };
                let part = |p: &[(Token, &str)]| {
                    let [from, to] = p else { return None };
                    Some((bound(from, i64::MIN)?, bound(to, i64::MAX)?)).filter(|(a, b)| a <= b)
                };
                let parts = || all.split(|t| t.0 == Token::Comma).map(part).collect::<Option<Vec<_>>>();
                self.range = Some(if auto { Vec::new() } else { parts()? });
            }
            "pad" => self.pad = Some(weighted(&all)?),
            "fallback" | "speak-as" => {
                let [(Token::Ident(i), _)] = &all[..] else { return None };
                let style = counter_style_name(i)?;
                // (Nothing is spoken here.)
                if name == "fallback" {
                    self.fallback = Some(style);
                }
            }
            _ => return None,
        }
        Some(())
    }

    /// The rule with these declarations; `None`: it defines nothing.
    pub(crate) fn of(name: String, decls: &[Declaration]) -> Option<CounterStyleRule> {
        let mut rule = CounterStyleRule::new(name);
        for d in decls.iter().filter(|d| !d.important) {
            rule.set(&d.name, &d.value.raw);
        }
        let (symbols, additive) = (rule.symbols.len(), rule.additive_symbols.len());
        let enough = match rule.system {
            CounterSystem::Additive => additive > 0,
            CounterSystem::Alphabetic | CounterSystem::Numeric => symbols > 1,
            CounterSystem::Extends(_) => symbols + additive == 0,
            _ => symbols > 0,
        };
        enough.then_some(rule)
    }
}

/// What scripts read of `@counter-style <prelude> { <text> }`: its name, its descriptors with
/// their values, and whether it defines a style. `None`: it is no such rule.
pub fn counter_style_text(prelude: &str, text: &str) -> Option<(String, Vec<(String, String)>, bool)> {
    let name = counter_style_rule_name(prelude)?;
    let decls = crate::parse_declarations(text);
    let mut is: Vec<(String, String)> = Vec::new();
    for d in decls.iter().filter(|d| !d.important) {
        if let Some(value) = counter_descriptor(&d.name, &d.value.raw) {
            is.retain(|i| i.0 != d.name);
            is.push((d.name.clone(), value));
        }
    }
    let defines = CounterStyleRule::of(name.clone(), &decls).is_some();
    Some((name, is, defines))
}

/// The value of a descriptor as scripts read it; `None`: it is invalid.
pub fn counter_descriptor(name: &str, value: &str) -> Option<String> {
    let value = value.trim();
    CounterStyleRule::new(String::new()).set(name, value)?;
    let text = |t: &(Token, &str)| match &t.0 {
        Token::Str(s) => quoted_string(s),
        Token::Ident(i) if matches!(name, "system" | "range") => i.to_ascii_lowercase(),
        Token::Ident(i) => escape_ident(i),
        _ => t.1.to_string(),
    };
    let all = tokens(value);
    if let ("system", [_, style]) = (name, &all[..]) {
        if let Token::Ident(i) = &style.0 {
            return Some(format!("extends {}", escape_ident(&counter_style_name(i)?)));
        }
    }
    let part = |part: &[(Token, &str)]| {
        let mut part: Vec<_> = part.iter().collect();
        // The number is first.
        if matches!(name, "pad" | "additive-symbols") {
            part.sort_by_key(|t| integer(t).is_none());
        }
        part.into_iter().map(text).collect::<Vec<_>>().join(" ")
    };
    Some(all.split(|t| t.0 == Token::Comma).map(part).collect::<Vec<_>>().join(", "))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn descriptors() {
        let of = |n, v| counter_descriptor(n, v);
        assert_eq!(of("pad", "'X' 10").as_deref(), Some("10 \"X\""));
        assert_eq!(of("additive-symbols", "'V' 5, 1 I").as_deref(), Some("5 \"V\", 1 I"));
        assert_eq!(of("range", "Infinite 0, 5 10").as_deref(), Some("infinite 0, 5 10"));
        assert_eq!(of("pad", "calc(-1 * (2 + 1)) X").as_deref(), Some("calc(-1 * (2 + 1)) X"));
        assert_eq!(of("range", "calc(1 + 1) 1"), None);
        assert_eq!(of("range", "calc(1px) 5"), None);
        assert_eq!(of("system", "extends Hebrew").as_deref(), Some("extends hebrew"));
        for (n, v) in [
            ("additive-symbols", "1 I, 5 V"), ("range", "0 -1"), ("range", ""), ("pad", "-1 X"), ("symbols", "inherit X"),
            ("system", "extends none"), ("system", "cyclic cyclic"), ("negative", "a b c"), ("fallback", "none"),
        ] {
            assert_eq!(of(n, v), None, "{n}: {v}");
        }
        let text = counter_style_text("a", "symbols: x; symbols: none y; symbols: 1; pad: 3 x !important");
        assert_eq!(text, Some(("a".into(), vec![("symbols".into(), "none y".into())], true)));
        assert_eq!(counter_style_rule_name(" disc "), None);
        assert_eq!(counter_style_rule_name("Foo").as_deref(), Some("Foo"));
        assert_eq!(counter_style_rule_name("Lower-Roman").as_deref(), Some("lower-roman"));
    }
}
