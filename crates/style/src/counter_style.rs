//! E236-M1: counter styles (CSS Counter Styles 3): the predefined ones, which are rules as
//! those of a page are, and the text they make of a number.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use starfish_dom::{Document, NodeId};
use starfish_css::{counter_style_name, CounterStyleRule, CounterSystem, Stylesheet};

use crate::scoped::SheetList;
use crate::{applies, Viewport};
use crate::computed::{ComputedStyle, Direction, WritingMode};

/// §6 and §7.1.
const PREDEFINED: &str = include_str!("counter_styles.css");

/// The longest text of a number. One that would be longer is written by the fallback.
const LONGEST: usize = 120;

/// A counter style, ready for use.
// (`Eq`: two `Rc`s of the same one are not compared in full.)
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CounterStyle {
    /// As the computed value has it: the name, or `symbols()`.
    pub name: Box<str>,
    system: System,
    negative: (Box<str>, Box<str>),
    prefix: Box<str>,
    suffix: Box<str>,
    /// `None`: that of the system.
    range: Option<Box<[(i64, i64)]>>,
    pad: (usize, Box<str>),
    /// `None`: `decimal`.
    fallback: Option<Rc<CounterStyle>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum System {
    Symbols(CounterSystem, Rc<[String]>),
    Additive(Rc<[(i64, String)]>),
    Longhand(&'static Longhand),
    Ethiopic,
    /// The triangle of a `<details>`.
    Disclosure { open: bool },
}

/// §7.1: a style with markers for tens, hundreds…
#[derive(Debug, PartialEq, Eq)]
struct Longhand {
    name: &'static str,
    /// The digits, then those for 10, 100 and 1,000.
    digits: &'static str,
    /// For 10⁴, 10⁸ and 10¹².
    groups: [&'static str; 3],
    negative: &'static str,
    kind: Kind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// With the zeros between digits; a ten is written without a one where it is informal.
    Chinese { informal: bool },
    /// No zeros.
    Formal,
    /// Nor ones before ten, hundred and thousand.
    Japanese,
    Korean,
}

const LONGHAND: [Longhand; 9] = [
    Longhand { name: "japanese-informal", digits: "〇一二三四五六七八九十百千", groups: ["万", "億", "兆"], negative: "マイナス", kind: Kind::Japanese },
    Longhand { name: "japanese-formal", digits: "零壱弐参四伍六七八九拾百阡", groups: ["萬", "億", "兆"], negative: "マイナス", kind: Kind::Formal },
    Longhand { name: "korean-hangul-formal", digits: "영일이삼사오육칠팔구십백천", groups: ["만 ", "억 ", "조 "], negative: "마이너스 ", kind: Kind::Formal },
    Longhand { name: "korean-hanja-informal", digits: "零一二三四五六七八九十百千", groups: ["萬 ", "億 ", "兆 "], negative: "마이너스 ", kind: Kind::Korean },
    Longhand { name: "korean-hanja-formal", digits: "零壹貳參四五六七八九拾百仟", groups: ["萬 ", "億 ", "兆 "], negative: "마이너스 ", kind: Kind::Formal },
    Longhand { name: "simp-chinese-informal", digits: "零一二三四五六七八九十百千", groups: ["万", "亿", "万亿"], negative: "负", kind: Kind::Chinese { informal: true } },
    Longhand { name: "simp-chinese-formal", digits: "零壹贰叁肆伍陆柒捌玖拾佰仟", groups: ["万", "亿", "万亿"], negative: "负", kind: Kind::Chinese { informal: false } },
    Longhand { name: "trad-chinese-informal", digits: "零一二三四五六七八九十百千", groups: ["萬", "億", "兆"], negative: "負", kind: Kind::Chinese { informal: true } },
    Longhand { name: "trad-chinese-formal", digits: "零壹貳參肆伍陸柒捌玖拾佰仟", groups: ["萬", "億", "兆"], negative: "負", kind: Kind::Chinese { informal: false } },
];

impl Longhand {
    fn text(&self, n: u64) -> Option<String> {
        if n >= 10_u64.pow(16) {
            return None;
        }
        let chars: Vec<char> = self.digits.chars().collect();
        if n == 0 {
            return Some(chars[0].to_string());
        }
        let mut out = String::new();
        let mut zero = false;
        for group in (0..4_u32).rev() {
            let value = n / 10_u64.pow(4 * group) % 10_000;
            let chinese = matches!(self.kind, Kind::Chinese { .. });
            if value == 0 {
                zero = true;
                continue;
            }
            for place in (0..4_u32).rev() {
                let digit = value / 10_u64.pow(place) % 10;
                if digit == 0 {
                    zero = true;
                    continue;
                }
                if std::mem::take(&mut zero) && chinese && !out.is_empty() {
                    out.push(chars[0]);
                }
                let no_one = digit == 1 && match self.kind {
                    Kind::Chinese { informal } => informal && place == 1 && value < 20,
                    Kind::Formal => false,
                    Kind::Japanese => place > 0 && (group, place) != (3, 3),
                    Kind::Korean => place > 0 || group == 1 && value == 1,
                };
                if !no_one {
                    out.push(chars[digit as usize]);
                }
                out.extend((place > 0).then(|| chars[9 + place as usize]));
            }
            // (The zeros at the end of a group are not said.)
            zero = false;
            out.push_str(group.checked_sub(1).map_or("", |g| self.groups[g as usize]));
        }
        out.truncate(out.trim_end().len());
        Some(out)
    }
}

/// §7.2
fn ethiopic(n: u64) -> Option<String> {
    let digit = |first: u32, d: u64| char::from_u32(first + d as u32 - 1);
    let mut groups = Vec::new();
    let mut rest = n;
    while rest > 0 {
        groups.push(rest % 100);
        rest /= 100;
    }
    let mut out = String::new();
    for (i, &value) in groups.iter().enumerate().rev() {
        let first = i + 1 == groups.len();
        let odd = i % 2 == 1;
        let silent = value == 0 || first && value == 1 && i > 0 || odd && value == 1;
        if !silent {
            out.extend((value >= 10).then(|| digit(0x1372, value / 10)).flatten());
            out.extend((value % 10 > 0).then(|| digit(0x1369, value % 10)).flatten());
        }
        if odd && value != 0 {
            out.push('\u{137B}');
        } else if !odd && i > 0 {
            out.push('\u{137C}');
        }
    }
    Some(out).filter(|t| !t.is_empty())
}

/// What `n` is in `system` over `symbols`.
fn symbols_text(system: &CounterSystem, symbols: &[String], value: i64) -> Option<String> {
    let len = symbols.len() as u64;
    let n = value.unsigned_abs();
    let places = |mut n: u64, from: u64| {
        let mut out = Vec::new();
        while n > 0 {
            n -= from;
            out.push(&*symbols[(n % len) as usize]);
            n /= len;
        }
        out.into_iter().rev().collect::<String>()
    };
    Some(match system {
        CounterSystem::Cyclic => symbols[(value - 1).rem_euclid(len as i64) as usize].clone(),
        CounterSystem::Fixed(first) => symbols.get(usize::try_from(value.checked_sub(*first)?).ok()?)?.clone(),
        CounterSystem::Symbolic => {
            let n = n.checked_sub(1)?;
            let (symbol, times) = (&symbols[(n % len) as usize], n / len + 1);
            (times <= LONGEST as u64).then(|| symbol.repeat(times as usize))?
        }
        CounterSystem::Alphabetic => places(Some(n).filter(|n| *n > 0)?, 1),
        CounterSystem::Numeric if n == 0 => symbols[0].clone(),
        _ => places(n, 0),
    })
}

fn additive(list: &[(i64, String)], n: u64) -> Option<String> {
    if n == 0 {
        return list.iter().find(|a| a.0 == 0).map(|a| a.1.clone());
    }
    let (mut rest, mut out) = (n, String::new());
    for (weight, symbol) in list.iter().filter(|a| a.0 > 0) {
        let times = rest / *weight as u64;
        if times > LONGEST as u64 {
            return None;
        }
        out += &symbol.repeat(times as usize);
        rest %= *weight as u64;
    }
    (rest == 0).then_some(out)
}

impl CounterStyle {
    fn plain(name: &str, system: System) -> CounterStyle {
        CounterStyle {
            name: name.into(),
            system,
            negative: ("-".into(), "".into()),
            prefix: "".into(),
            suffix: ". ".into(),
            range: None,
            pad: (0, "".into()),
            fallback: None,
        }
    }

    /// The initial `list-style-type`.
    pub(crate) fn disc() -> Rc<CounterStyle> {
        DISC.with(Rc::clone)
    }

    fn decimal(name: &str) -> CounterStyle {
        let digits = (0..10).map(|d| d.to_string()).collect();
        CounterStyle::plain(name, System::Symbols(CounterSystem::Numeric, digits))
    }

    /// `symbols(<system>? <string>+)`; `raw` is what is in the brackets.
    pub(crate) fn symbols_fn(raw: &str) -> Option<CounterStyle> {
        use starfish_css::Component;
        let comps = starfish_css::parse_component_values(raw);
        let (system, rest) = match comps.split_first() {
            Some((Component::Keyword(k), rest)) => (k.to_ascii_lowercase(), rest),
            _ => ("symbolic".to_string(), &comps[..]),
        };
        let strings = rest.iter().map(|c| match c {
            Component::Str(s) => Some(s.clone()),
            _ => None,
        });
        let symbols = strings.collect::<Option<Rc<[String]>>>()?;
        let (kind, least) = match &*system {
            "cyclic" => (CounterSystem::Cyclic, 1),
            "numeric" => (CounterSystem::Numeric, 2),
            "alphabetic" => (CounterSystem::Alphabetic, 2),
            "symbolic" => (CounterSystem::Symbolic, 1),
            "fixed" => (CounterSystem::Fixed(1), 1),
            _ => return None,
        };
        (symbols.len() >= least).then_some(())?;
        let words = (system != "symbolic").then_some(system).into_iter();
        let words = words.chain(symbols.iter().map(|s| starfish_css::quoted_string(s)));
        let name = format!("symbols({})", words.collect::<Vec<_>>().join(" "));
        Some(CounterStyle { suffix: " ".into(), ..CounterStyle::plain(&name, System::Symbols(kind, symbols)) })
    }

    /// The text of `value` without prefix and suffix, in what has the style `around`.
    pub fn text(&self, value: i64, around: &ComputedStyle) -> String {
        let mut style = Some(self);
        // (A fallback is made before what falls back on it: there is an end.)
        while let Some(s) = style {
            if let Some(text) = s.own_text(value, around) {
                return text;
            }
            style = s.fallback.as_deref();
        }
        value.to_string()
    }

    /// §2.1, without the fallback.
    fn own_text(&self, value: i64, around: &ComputedStyle) -> Option<String> {
        let all = (i64::MIN, i64::MAX);
        let least = match &self.system {
            System::Symbols(CounterSystem::Alphabetic | CounterSystem::Symbolic, _) | System::Ethiopic => 1,
            System::Additive(_) => 0,
            _ => i64::MIN,
        };
        let auto = [(least, all.1)];
        let ranges = self.range.as_deref().unwrap_or(&auto);
        if !ranges.iter().any(|r| (r.0..=r.1).contains(&value)) {
            return None;
        }
        let n = value.unsigned_abs();
        let text = match &self.system {
            System::Symbols(system, symbols) => symbols_text(system, symbols, value)?,
            System::Additive(list) => additive(list, n)?,
            System::Longhand(l) => l.text(n)?,
            System::Ethiopic => ethiopic(n)?,
            System::Disclosure { open } => arrow(*open, around).to_string(),
        };
        let signed = !matches!(self.system, System::Symbols(CounterSystem::Cyclic | CounterSystem::Fixed(_), _) | System::Disclosure { .. });
        let (before, after) = match value < 0 && signed {
            true => (&*self.negative.0, &*self.negative.1),
            false => ("", ""),
        };
        // shortcut: the usual marks, not all that makes one character of several; take the
        // segmentation of Unicode when a page pads with others.
        let marks = |c: &char| !matches!(c, '\u{300}'..='\u{36F}' | '\u{200D}' | '\u{FE00}'..='\u{FE0F}');
        let long = |s: &str| s.chars().filter(marks).count();
        let missing = self.pad.0.saturating_sub(long(&text) + long(before) + long(after));
        if missing > LONGEST || long(&text) > LONGEST {
            return None;
        }
        Some([before, &self.pad.1.repeat(missing), &text, after].concat())
    }

    /// Whether the text depends on the number.
    pub fn counts(&self) -> bool {
        let one = matches!(&self.system, System::Symbols(CounterSystem::Cyclic, s) if s.len() == 1);
        !(one || matches!(self.system, System::Disclosure { .. })) || self.range.is_some() || self.pad.0 > 0
    }

    /// With what is around it, as a list marker. A disc, circle or square is that alone:
    /// it is drawn, and has its own room.
    pub fn marker(&self, value: i64, around: &ComputedStyle) -> String {
        let text = self.text(value, around);
        if matches!(&*self.name, "disc" | "circle" | "square") {
            return text;
        }
        [&self.prefix, &*text, &self.suffix].concat()
    }

    /// What `rule` makes of `base`, which its system extends.
    fn with(&self, rule: &CounterStyleRule, fallback: Option<Rc<CounterStyle>>) -> CounterStyle {
        let or = |own: &Option<String>, base: &str| own.as_deref().unwrap_or(base).into();
        CounterStyle {
            name: rule.name.as_str().into(),
            system: self.system.clone(),
            negative: rule.negative.as_ref().map_or_else(|| self.negative.clone(), |n| (n.0.as_str().into(), n.1.as_str().into())),
            prefix: or(&rule.prefix, &self.prefix),
            suffix: or(&rule.suffix, &self.suffix),
            range: match &rule.range {
                Some(r) => (!r.is_empty()).then(|| r.as_slice().into()),
                None => self.range.clone(),
            },
            pad: rule.pad.as_ref().map_or_else(|| self.pad.clone(), |p| (usize::try_from(p.0).unwrap_or(usize::MAX), p.1.as_str().into())),
            fallback: if rule.fallback.is_some() { fallback } else { self.fallback.clone() },
        }
    }
}

/// The triangle points to where the text begins, or to where the block goes.
fn arrow(open: bool, around: &ComputedStyle) -> char {
    let rtl = around.direction == Direction::Rtl;
    match (around.writing_mode, open) {
        (WritingMode::HorizontalTb, true) => '▾',
        (WritingMode::HorizontalTb, false) => if rtl { '◂' } else { '▸' },
        (_, false) => if rtl { '▴' } else { '▾' },
        (WritingMode::VerticalLr | WritingMode::SidewaysLr, true) => '▸',
        (_, true) => '◂',
    }
}

/// The counter styles that the names in a tree stand for.
#[derive(Debug, Default)]
pub struct CounterStyles {
    rules: HashMap<String, CounterStyleRule>,
    /// Those of the tree around this one.
    outer: Option<Rc<CounterStyles>>,
    /// Of those of the page: the ones of the shadow trees that have rules, or are in one
    /// that has.
    trees: HashMap<NodeId, Rc<CounterStyles>>,
    made: RefCell<HashMap<String, Rc<CounterStyle>>>,
}

thread_local! {
    static DISC: Rc<CounterStyle> = Rc::new(builtin("disc").expect("a predefined one"));
    static UA: Rc<CounterStyles> = Rc::new(CounterStyles {
        rules: rules_of([&starfish_css::parse_stylesheet(PREDEFINED)].into_iter()),
        ..CounterStyles::default()
    });
}

/// The last rule of each name.
fn rules_of<'a>(sheets: impl Iterator<Item = &'a Stylesheet>) -> HashMap<String, CounterStyleRule> {
    sheets.flat_map(|s| &s.counter_style_rules).map(|r| (r.name.clone(), r.clone())).collect()
}

impl CounterStyles {
    /// Those of the page, whose sheets are `sheets`, and of its shadow trees.
    pub(crate) fn of(doc: &Document, sheets: &[Stylesheet], vp: Viewport, trees: &HashMap<NodeId, SheetList>) -> CounterStyles {
        let active = |list: &[Stylesheet]| rules_of(list.iter().filter(|s| applies(s, vp)));
        let page = || CounterStyles { rules: active(sheets), ..CounterStyles::default() };
        let mut out = page();
        if trees.values().all(|list| list.iter().all(|s| s.counter_style_rules.is_empty())) {
            return out;
        }
        let page = Rc::new(page());
        for &sr in trees.keys() {
            // From the outermost one that is not there yet.
            let up = |sr: &NodeId| doc.parent(*sr).and_then(|host| doc.enclosing_shadow_root(host));
            let around: Vec<_> = std::iter::successors(Some(sr), up).collect();
            let mut outer = page.clone();
            for sr in around.into_iter().rev() {
                let own = out.trees.entry(sr).or_insert_with(|| {
                    let rules = trees.get(&sr).map(|list| active(list)).unwrap_or_default();
                    Rc::new(CounterStyles { rules, outer: Some(outer), ..CounterStyles::default() })
                });
                outer = own.clone();
            }
        }
        out
    }

    /// Those that a name in `tree` stands for.
    pub(crate) fn within(&self, tree: Option<NodeId>) -> &CounterStyles {
        tree.and_then(|sr| self.trees.get(&sr)).map_or(self, |t| t)
    }

    /// The one named `ident`, `decimal` under that name where there is none; `None`: it is no
    /// name.
    pub fn get(&self, ident: &str) -> Option<Rc<CounterStyle>> {
        let name = counter_style_name(ident)?;
        Some(self.find(&name, 0).unwrap_or_else(|| Rc::new(CounterStyle::decimal(&name))))
    }

    /// `depth`: how many rules it is for.
    fn find(&self, name: &str, depth: usize) -> Option<Rc<CounterStyle>> {
        if let Some(made) = self.made.borrow().get(name) {
            return Some(made.clone());
        }
        let style = match self.rules.get(name) {
            // shortcut: a longer chain ends in `decimal`; that is for pages which want to
            // overflow the stack.
            Some(_) if depth > 32 => return None,
            Some(rule) => Rc::new(self.make(rule, depth)),
            None => match &self.outer {
                Some(outer) => return outer.find(name, depth),
                None => match UA.with(Rc::clone) {
                    ua if std::ptr::eq(&*ua, self) => Rc::new(builtin(name)?),
                    ua => return ua.find(name, depth),
                },
            },
        };
        // (What falls back in a circle depends on where that began.)
        if depth == 0 {
            self.made.borrow_mut().insert(name.to_string(), style.clone());
        }
        Some(style)
    }

    /// Whether `rule` extends itself in the end.
    fn circular(&self, rule: &CounterStyleRule) -> bool {
        let base = |r: &CounterStyleRule| match &r.system {
            CounterSystem::Extends(base) => self.rules.get(base),
            _ => None,
        };
        std::iter::successors(base(rule), |r| base(r)).take(33).any(|r| std::ptr::eq(r, rule))
    }

    fn make(&self, rule: &CounterStyleRule, depth: usize) -> CounterStyle {
        let initial = CounterStyle::decimal("decimal");
        let fallback = rule.fallback.as_ref().and_then(|f| self.find(f, depth + 1));
        match &rule.system {
            CounterSystem::Extends(_) if self.circular(rule) => initial.with(rule, fallback),
            CounterSystem::Extends(base) => match self.find(base, depth + 1) {
                Some(base) => base.with(rule, fallback),
                None => initial.with(rule, fallback),
            },
            system => {
                let system = match system {
                    CounterSystem::Additive => System::Additive(rule.additive_symbols.as_slice().into()),
                    system => System::Symbols(system.clone(), rule.symbols.as_slice().into()),
                };
                CounterStyle { system, ..initial }.with(rule, fallback)
            }
        }
    }
}

/// Those that no rule can say.
fn builtin(name: &str) -> Option<CounterStyle> {
    let cjk = |suffix: &str| {
        let digits = "〇一二三四五六七八九".chars().map(String::from).collect();
        let decimal = CounterStyle::plain("cjk-decimal", System::Symbols(CounterSystem::Numeric, digits));
        (suffix.into(), Some(Rc::new(CounterStyle { range: Some([(0, i64::MAX)].into()), ..decimal })))
    };
    if let Some(l) = LONGHAND.iter().find(|l| l.name == name) {
        let (suffix, fallback) = cjk(if l.groups[0].ends_with(' ') { ", " } else { "、" });
        let negative = (l.negative.into(), "".into());
        return Some(CounterStyle { suffix, fallback, negative, ..CounterStyle::plain(name, System::Longhand(l)) });
    }
    let symbol = |c: &str| System::Symbols(CounterSystem::Cyclic, [c.to_string()].into());
    let (system, suffix) = match name {
        "decimal" => return Some(CounterStyle::decimal(name)),
        "disc" => (symbol("•"), " "),
        "circle" => (symbol("◦"), " "),
        "square" => (symbol("▪"), " "),
        "ethiopic-numeric" => (System::Ethiopic, "/ "),
        "disclosure-open" => (System::Disclosure { open: true }, " "),
        "disclosure-closed" => (System::Disclosure { open: false }, " "),
        _ => return None,
    };
    Some(CounterStyle { suffix: suffix.into(), ..CounterStyle::plain(name, system) })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(styles: &CounterStyles, name: &str, n: i64) -> String {
        styles.get(name).unwrap().text(n, &ComputedStyle::initial())
    }

    fn of(css: &str) -> CounterStyles {
        CounterStyles { rules: rules_of([&starfish_css::parse_stylesheet(css)].into_iter()), ..CounterStyles::default() }
    }

    #[test]
    fn predefined() {
        let none = of("");
        for (name, n, is) in [
            ("decimal", -7, "-7"), ("decimal-leading-zero", 5, "05"), ("decimal-leading-zero", -5, "-5"),
            ("lower-roman", 1999, "mcmxcix"), ("upper-roman", 4, "IV"), ("lower-roman", 4000, "4000"),
            ("lower-latin", 28, "ab"), ("upper-alpha", 26, "Z"), ("lower-alpha", 0, "0"), ("lower-greek", 25, "αα"),
            ("armenian", 1999, "ՌՋՂԹ"), ("lower-armenian", 11, "ժա"), ("georgian", 10000, "ჵ"), ("georgian", 0, "0"),
            ("hebrew", 15, "טו"), ("hebrew", 1115, "א׳קטו"), ("cjk-decimal", 105, "一〇五"), ("cjk-decimal", -1, "-1"),
            ("katakana", 2, "イ"), ("hiragana-iroha", 1, "い"), ("cjk-heavenly-stem", 11, "一一"), ("thai", 10, "๑๐"),
            ("simp-chinese-informal", 10, "十"), ("trad-chinese-formal", 6001, "陸仟零壹"),
            ("trad-chinese-informal", 100_001_000, "一億零一千"), ("simp-chinese-formal", 1_000_000_000_001, "壹万亿零壹"),
            ("japanese-informal", 11_000, "一万千"), ("japanese-formal", -1, "マイナス壱"), ("korean-hanja-informal", 12_345, "萬 二千三百四十五"),
            ("korean-hangul-formal", 1001, "일천일"), ("japanese-formal", i64::MAX, "九二二三三七二〇三六八五四七七五八〇七"),
            ("ethiopic-numeric", 100, "፻"), ("ethiopic-numeric", 78_010_092, "፸፰፻፩፼፺፪"), ("ethiopic-numeric", 1_000_000, "፻፼"),
            ("disclosure-closed", 1, "▸"), ("not-there", 3, "3"),
        ] {
            assert_eq!(text(&none, name, n), is, "{name} {n}");
        }
        assert!(none.get("none").is_none());
        // Every name is there.
        assert_eq!(&*none.get("Trad-Chinese-Formal").unwrap().name, "trad-chinese-formal");
    }

    #[test]
    fn rules() {
        let s = of("@counter-style a { system: fixed; symbols: a b; fallback: b }
            @counter-style b { system: fixed 2; symbols: d e; fallback: a }
            @counter-style c { system: extends d; prefix: c } @counter-style d { system: extends c; suffix: d }
            @counter-style n { system: extends decimal; negative: '(' ')'; pad: 5 '0' }
            @counter-style r { system: extends upper-roman; range: 2 3, 5 infinite }
            @counter-style z { system: additive; additive-symbols: 5 V, 3 x }
            @counter-style s { symbols: '*' } @counter-style big { system: extends decimal; pad: 2000000000 x }
            @counter-style decimal { system: cyclic; symbols: no }");
        let all = |name: &str, n: &[i64]| n.iter().map(|&n| text(&s, name, n)).collect::<Vec<_>>().join(" ");
        assert_eq!(all("a", &[1, 2, 3, 4, -1]), "a b e 4 -1");
        assert_eq!(all("b", &[1, 2, 3, 4]), "a d e 4");
        assert_eq!(s.get("c").unwrap().marker(1, &ComputedStyle::initial()), "c1. ");
        assert_eq!(s.get("d").unwrap().marker(1, &ComputedStyle::initial()), "1d");
        assert_eq!(all("n", &[-3, 12]), "(003) 00012");
        assert_eq!(all("r", &[1, 2, 4, 5]), "1 II 4 V");
        assert_eq!(all("z", &[8, 9, 0]), "Vx 9 0");
        assert_eq!(all("s", &[3, 2_000_000_000, 0]), "*** 2000000000 0");
        assert_eq!(all("big", &[1]), "1");
        assert_eq!(all("decimal", &[1]), "1");
    }

    #[test]
    fn symbols_function() {
        let of = |raw: &str| CounterStyle::symbols_fn(raw);
        assert_eq!(of("numeric '0' '1'").unwrap().text(3, &ComputedStyle::initial()), "11");
        assert_eq!(&*of(" symbolic  'a'").unwrap().name, "symbols(\"a\")");
        assert!(of("alphabetic 'a'").is_none() && of("extends 'a'").is_none() && of("cyclic a").is_none());
    }
}
