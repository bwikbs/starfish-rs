//! CSS counters (E16-M1): a scoped counter stack tracked through the style
//! tree, plus `counter()`/`counters()` formatting for `content`.
//!
//! `counter-reset` pushes a new value onto each named counter's stack (entering
//! a fresh scope); `counter-increment` adds to the innermost value.
//! `style_node` reverts each element's resets after descending its subtree (so
//! a counter scope is bounded to the element + its descendants), while leaving
//! increments in place so later siblings keep accumulating.

use std::collections::HashMap;

use crate::computed::ComputedStyle;

/// A live counter set: each counter name maps to a stack of values, innermost
/// (current scope) last. Empty stack ⇒ the counter is not yet instantiated.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct CounterState {
    /// E120-M2: each value with the tree level of the element that made it.
    map: HashMap<String, Vec<(i32, u32)>>,
    /// E120-M2: the tree level the walk is at: an element's pseudo-elements
    /// and children are one deeper than it.
    level: u32,
    // E53-M3: the current quote-nesting depth, threaded through the pre-order
    // style walk alongside the counters. `content: open-quote` increments it (and
    // its `::before` is resolved with the pre-increment depth); `close-quote`
    // decrements it (resolved with the post-decrement depth). Quote depth is a
    // single document-order counter, so it deliberately is NOT scoped/undone the
    // way `counter-reset` is.
    pub(crate) quote_depth: u32,
    /// E95-M2: some pseudo's matched `content` uses counters or quotes (set by
    /// `cascade_pseudo`): E154-M5: the state before that, with which an incremental
    /// restyle can do it again.
    pub(crate) touched: Option<Box<CounterState>>,
}

/// E105-M5: the counters an element or a pseudo-element changes.
pub(crate) fn counts(s: &ComputedStyle) -> bool {
    !(s.counter_reset.is_empty() && s.counter_increment.is_empty() && s.counter_set.is_empty())
}

impl CounterState {
    /// E154-M5: the state is about to be read or changed by a pseudo-element.
    pub(crate) fn touch(&mut self) {
        if self.touched.is_none() {
            self.touched = Some(Box::new(self.clone()));
        }
    }

    /// E154-M5: what a pseudo-element started with and what it left; `None`: it did
    /// not look.
    pub(crate) fn take_touched(&mut self) -> Option<Box<(CounterState, CounterState)>> {
        self.touched.take().map(|before| Box::new((*before, self.clone())))
    }

    /// E105-M5: do what `style` says, in the order of css-lists-3: reset,
    /// increment, set. E120-M2: a counter lives until its element's parent
    /// ends (`leave`): its following siblings are in its scope (CSS 2.1
    /// §12.4.1).
    pub(crate) fn apply(&mut self, style: &ComputedStyle) {
        self.apply_reset(&style.counter_reset);
        self.apply_increment(&style.counter_increment);
        for (name, value) in &style.counter_set {
            let level = self.level;
            let stack = self.map.entry(name.clone()).or_default();
            match stack.last_mut() {
                Some(top) => top.0 = *value,
                None => stack.push((*value, level)),
            }
        }
    }

    /// Apply `counter-reset`: a new innermost counter for each name, which
    /// (E120-M2) takes the place of one a previous sibling made.
    pub(crate) fn apply_reset(&mut self, resets: &[(String, i32)]) {
        let level = self.level;
        for (name, value) in resets {
            let stack = self.map.entry(name.clone()).or_default();
            match stack.last_mut() {
                Some(top) if top.1 == level => *top = (*value, level),
                _ => stack.push((*value, level)),
            }
        }
    }

    /// E120-M2: into an element's pseudo-elements and children.
    pub(crate) fn enter(&mut self) {
        self.level += 1;
    }

    /// E120-M2: out of them: the counters they made end.
    pub(crate) fn leave(&mut self) {
        let level = self.level;
        for stack in self.map.values_mut() {
            while stack.last().is_some_and(|top| top.1 >= level) {
                stack.pop();
            }
        }
        self.level -= 1;
    }

    /// Apply `counter-increment`: add `delta` to the innermost value, or, if the
    /// counter does not exist yet, instantiate it at `delta` (per spec, an
    /// increment on a non-existent counter acts as `counter-reset: name 0`
    /// followed by the increment).
    pub(crate) fn apply_increment(&mut self, incs: &[(String, i32)]) {
        let level = self.level;
        for (name, delta) in incs {
            let stack = self.map.entry(name.clone()).or_default();
            match stack.last_mut() {
                Some(top) => top.0 += delta,
                None => stack.push((*delta, level)),
            }
        }
    }

    /// The innermost value of `name`, or 0 if the counter does not exist.
    pub(crate) fn value(&self, name: &str) -> i32 {
        self.map
            .get(name)
            .and_then(|s| s.last())
            .map_or(0, |top| top.0)
    }

    /// The full nesting stack of `name` (outermost→innermost), empty if absent.
    pub(crate) fn stack(&self, name: &str) -> Vec<i32> {
        self.map
            .get(name)
            .map_or(Vec::new(), |s| s.iter().map(|top| top.0).collect())
    }

    /// E53-M3: resolve a quote operation against `pairs` ((open, close) marks by
    /// nesting level), mutating the quote depth, and return the emitted string.
    ///
    /// Per CSS Generated Content §2:
    /// - `open-quote`  → emit `pairs[min(depth, last)].0`, then `depth += 1`.
    /// - `close-quote` → `depth = depth.saturating_sub(1)`, then emit
    ///   `pairs[min(depth, last)].1`.
    /// - `no-open-quote`/`no-close-quote` adjust depth identically but emit "".
    ///
    /// An empty `pairs` (`quotes: none`) emits "" for every operation while still
    /// tracking depth.
    pub(crate) fn apply_quote(&mut self, op: QuoteOp, pairs: &[(String, String)]) -> String {
        quote_mark(&mut self.quote_depth, op, pairs)
    }
}

/// E53-M3: [`CounterState::apply_quote`] on a quote depth of its own.
/// E120-M3: a close-quote at depth 0 is ignored (CSS 2.1 §12.3.2).
pub(crate) fn quote_mark(depth: &mut u32, op: QuoteOp, pairs: &[(String, String)]) -> String {
    let last = pairs.len().saturating_sub(1);
    match op {
        QuoteOp::Open => {
            let mark = pairs
                .get((*depth as usize).min(last))
                .map(|p| p.0.clone())
                .unwrap_or_default();
            *depth += 1;
            mark
        }
        QuoteOp::Close if *depth == 0 => String::new(),
        QuoteOp::Close => {
            *depth -= 1;
            pairs
                .get((*depth as usize).min(last))
                .map(|p| p.1.clone())
                .unwrap_or_default()
        }
        QuoteOp::NoOpen => {
            *depth += 1;
            String::new()
        }
        QuoteOp::NoClose => {
            *depth = depth.saturating_sub(1);
            String::new()
        }
    }
}

/// E115-M4: the marks of `quotes: auto` for language tag `lang` (CLDR
/// delimiters, as Chrome's table): the outer then the inner pair. The tag is
/// matched whole, then without its last subtag; English marks otherwise.
// shortcut: the languages of the WPT tests and the widely used ones, not
// all of CLDR; add rows when a page needs them.
pub(crate) fn auto_quotes(lang: &str) -> Vec<(String, String)> {
    const TABLE: &[(&str, [&str; 4])] = &[
        ("am", ["«", "»", "‹", "›"]),
        ("ar", ["”", "“", "’", "‘"]),
        ("cs", ["„", "“", "‚", "‘"]),
        ("da", ["“", "”", "‘", "’"]),
        ("de", ["„", "“", "‚", "‘"]),
        ("el", ["«", "»", "“", "”"]),
        ("es", ["«", "»", "“", "”"]),
        ("fa", ["«", "»", "‹", "›"]),
        ("fi", ["”", "”", "’", "’"]),
        ("fr", ["«", "»", "«", "»"]),
        ("fr-ch", ["«", "»", "‹", "›"]),
        ("he", ["”", "”", "’", "’"]),
        ("hu", ["„", "”", "»", "«"]),
        ("it", ["«", "»", "“", "”"]),
        ("ja", ["「", "」", "『", "』"]),
        ("nb", ["«", "»", "‘", "’"]),
        ("nl", ["‘", "’", "‘", "’"]),
        ("pl", ["„", "”", "«", "»"]),
        ("pt-pt", ["«", "»", "“", "”"]),
        ("ru", ["«", "»", "„", "“"]),
        ("sv", ["”", "”", "’", "’"]),
        ("uk", ["«", "»", "„", "“"]),
        ("zh-hant", ["「", "」", "『", "』"]),
        ("zh-hk", ["「", "」", "『", "』"]),
        ("zh-tw", ["「", "」", "『", "』"]),
    ];
    let mut tag = lang.to_ascii_lowercase();
    let marks = loop {
        if let Some((_, m)) = TABLE.iter().find(|(t, _)| *t == tag) {
            break *m;
        }
        match tag.rfind('-') {
            Some(i) => tag.truncate(i),
            None => break ["“", "”", "‘", "’"],
        }
    };
    vec![
        (marks[0].into(), marks[1].into()),
        (marks[2].into(), marks[3].into()),
    ]
}

/// E53-M3: a `content` quote operation (the four `*-quote` keywords).
#[derive(Clone, Copy)]
pub(crate) enum QuoteOp {
    Open,
    Close,
    NoOpen,
    NoClose,
}

impl QuoteOp {
    /// E120-M3: the operation keyword `k` names.
    pub(crate) fn of(k: &str) -> Option<QuoteOp> {
        Some(match k.to_ascii_lowercase().as_str() {
            "open-quote" => QuoteOp::Open,
            "close-quote" => QuoteOp::Close,
            "no-open-quote" => QuoteOp::NoOpen,
            "no-close-quote" => QuoteOp::NoClose,
            _ => return None,
        })
    }
}

/// A `counter()`/`counters()` style argument, and that of a list marker.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CounterStyleKind {
    Decimal,
    DecimalLeadingZero,
    LowerGreek,
    LowerRoman,
    UpperRoman,
    LowerAlpha,
    UpperAlpha,
    /// E120-M1: the symbol styles (cyclic, CSS Counter Styles 3 §6.2).
    Disc,
    Circle,
    Square,
    DisclosureOpen,
    DisclosureClosed,
    /// E120-M1: additive (§6.4) and other predefined styles (§7).
    UpperArmenian,
    LowerArmenian,
    Georgian,
    CjkDecimal,
    Hiragana,
    Katakana,
    /// `none`: no text at all.
    None,
}

impl CounterStyleKind {
    /// Map a `<counter-style>` keyword to a kind, defaulting to `Decimal` for
    /// unknown / unsupported styles.
    fn from_keyword(k: &str) -> CounterStyleKind {
        match k.trim() {
            k if k.eq_ignore_ascii_case("none") => CounterStyleKind::None,
            k => CounterStyleKind::numbering(k).unwrap_or(CounterStyleKind::Decimal),
        }
    }

    /// The numbering system `k` names.
    pub(crate) fn numbering(k: &str) -> Option<CounterStyleKind> {
        Some(match k.to_ascii_lowercase().as_str() {
            "decimal" => CounterStyleKind::Decimal,
            "decimal-leading-zero" => CounterStyleKind::DecimalLeadingZero,
            "lower-roman" => CounterStyleKind::LowerRoman,
            "upper-roman" => CounterStyleKind::UpperRoman,
            "lower-alpha" | "lower-latin" => CounterStyleKind::LowerAlpha,
            "upper-alpha" | "upper-latin" => CounterStyleKind::UpperAlpha,
            "lower-greek" => CounterStyleKind::LowerGreek,
            "disc" => CounterStyleKind::Disc,
            "circle" => CounterStyleKind::Circle,
            "square" => CounterStyleKind::Square,
            "disclosure-open" => CounterStyleKind::DisclosureOpen,
            "disclosure-closed" => CounterStyleKind::DisclosureClosed,
            "armenian" | "upper-armenian" => CounterStyleKind::UpperArmenian,
            "lower-armenian" => CounterStyleKind::LowerArmenian,
            "georgian" => CounterStyleKind::Georgian,
            "cjk-decimal" => CounterStyleKind::CjkDecimal,
            "hiragana" => CounterStyleKind::Hiragana,
            "katakana" => CounterStyleKind::Katakana,
            _ => return None,
        })
    }
}

/// Format a counter value `v` with `style`.
pub fn format_counter(v: i32, style: CounterStyleKind) -> String {
    match style {
        CounterStyleKind::Decimal => v.to_string(),
        CounterStyleKind::DecimalLeadingZero if v < 0 => format!("-{:02}", v.unsigned_abs()),
        CounterStyleKind::DecimalLeadingZero => format!("{v:02}"),
        CounterStyleKind::LowerGreek => alphabetic(v, "αβγδεζηθικλμνξοπρστυφχψω"),
        CounterStyleKind::LowerRoman => to_roman(v, false),
        CounterStyleKind::UpperRoman => to_roman(v, true),
        CounterStyleKind::LowerAlpha => to_alpha(v, false),
        CounterStyleKind::UpperAlpha => to_alpha(v, true),
        CounterStyleKind::Disc => "\u{2022}".into(),
        CounterStyleKind::Circle => "\u{25E6}".into(),
        CounterStyleKind::Square => "\u{25AA}".into(),
        CounterStyleKind::DisclosureOpen => "\u{25BE}".into(),
        CounterStyleKind::DisclosureClosed => "\u{25B8}".into(),
        CounterStyleKind::UpperArmenian => armenian(v, 0x531),
        CounterStyleKind::LowerArmenian => armenian(v, 0x561),
        CounterStyleKind::Georgian => additive(v, 19999, &GEORGIAN),
        CounterStyleKind::CjkDecimal if v < 0 => format!("-{}", cjk_decimal(v.unsigned_abs())),
        CounterStyleKind::CjkDecimal => cjk_decimal(v.unsigned_abs()),
        CounterStyleKind::Hiragana => alphabetic(v, HIRAGANA),
        CounterStyleKind::Katakana => alphabetic(v, KATAKANA),
        CounterStyleKind::None => String::new(),
    }
}

/// E120-M1: an additive style (CSS Counter Styles 3 §6.4) over 1..=`max`,
/// `table` from the largest weight; decimal outside.
fn additive(v: i32, max: i32, table: &[(i32, char)]) -> String {
    if !(1..=max).contains(&v) {
        return v.to_string();
    }
    let (mut n, mut out) = (v, String::new());
    for &(weight, c) in table {
        while n >= weight {
            out.push(c);
            n -= weight;
        }
    }
    out
}

/// E120-M1: `armenian`: 1–9, 10–90, 100–900, 1000–9000 are 36 letters in a
/// row from `first` (Ա, or ա).
fn armenian(v: i32, first: u32) -> String {
    let table: Vec<(i32, char)> = (0..36u32)
        .rev()
        .map(|i| {
            (
                10_i32.pow(i / 9) * (i % 9 + 1) as i32,
                char::from_u32(first + i).unwrap_or('?'),
            )
        })
        .collect();
    additive(v, 9999, &table)
}

#[rustfmt::skip]
const GEORGIAN: [(i32, char); 37] = [
    (10000, 'ჵ'), (9000, 'ჰ'), (8000, 'ჯ'), (7000, 'ჴ'), (6000, 'ხ'), (5000, 'ჭ'),
    (4000, 'წ'), (3000, 'ძ'), (2000, 'ც'), (1000, 'ჩ'), (900, 'შ'), (800, 'ყ'),
    (700, 'ღ'), (600, 'ქ'), (500, 'ფ'), (400, 'ჳ'), (300, 'ტ'), (200, 'ს'),
    (100, 'რ'), (90, 'ჟ'), (80, 'პ'), (70, 'ო'), (60, 'ჲ'), (50, 'ნ'), (40, 'მ'),
    (30, 'ლ'), (20, 'კ'), (10, 'ი'), (9, 'თ'), (8, 'ჱ'), (7, 'ზ'), (6, 'ვ'),
    (5, 'ე'), (4, 'დ'), (3, 'გ'), (2, 'ბ'), (1, 'ა'),
];

/// E120-M1: the system and symbols of a predefined style that is numeric,
/// alphabetic or cyclic, for an `@counter-style` that extends it.
pub(crate) fn builtin_symbols(name: &str) -> Option<(CounterSystem, Vec<String>)> {
    let chars = |s: &str| s.chars().map(String::from).collect();
    use CounterStyleKind as K;
    Some(match CounterStyleKind::numbering(name)? {
        K::Decimal => (CounterSystem::Numeric, chars("0123456789")),
        K::CjkDecimal => (CounterSystem::Numeric, chars("〇一二三四五六七八九")),
        K::LowerAlpha => (
            CounterSystem::Alphabetic,
            chars("abcdefghijklmnopqrstuvwxyz"),
        ),
        K::UpperAlpha => (
            CounterSystem::Alphabetic,
            chars("ABCDEFGHIJKLMNOPQRSTUVWXYZ"),
        ),
        K::LowerGreek => (CounterSystem::Alphabetic, chars("αβγδεζηθικλμνξοπρστυφχψω")),
        K::Hiragana => (CounterSystem::Alphabetic, chars(HIRAGANA)),
        K::Katakana => (CounterSystem::Alphabetic, chars(KATAKANA)),
        k @ (K::Disc | K::Circle | K::Square) => {
            (CounterSystem::Cyclic, vec![format_counter(1, k)])
        }
        _ => return None,
    })
}

const HIRAGANA: &str = "あいうえおかきくけこさしすせそたちつてとなにぬねのはひふへほまみむめもやゆよらりるれろわゐゑをん";
const KATAKANA: &str = "アイウエオカキクケコサシスセソタチツテトナニヌネノハヒフヘホマミムメモヤユヨラリルレロワヰヱヲン";

/// E120-M1: `cjk-decimal`, the digits 〇 一 … 九.
fn cjk_decimal(v: u32) -> String {
    const DIGITS: [char; 10] = ['〇', '一', '二', '三', '四', '五', '六', '七', '八', '九'];
    v.to_string()
        .bytes()
        .map(|b| DIGITS[(b - b'0') as usize])
        .collect()
}

/// Roman numerals for 1..=3999; outside that range falls back to decimal.
fn to_roman(v: i32, upper: bool) -> String {
    if !(1..=3999).contains(&v) {
        return v.to_string();
    }
    const TABLE: [(i32, &str); 13] = [
        (1000, "m"),
        (900, "cm"),
        (500, "d"),
        (400, "cd"),
        (100, "c"),
        (90, "xc"),
        (50, "l"),
        (40, "xl"),
        (10, "x"),
        (9, "ix"),
        (5, "v"),
        (4, "iv"),
        (1, "i"),
    ];
    let mut n = v;
    let mut out = String::new();
    for (val, sym) in TABLE {
        while n >= val {
            out.push_str(sym);
            n -= val;
        }
    }
    if upper {
        out.to_ascii_uppercase()
    } else {
        out
    }
}

/// Bijective numbering in the letters of `alphabet` (1→a, 26→z, 27→aa). Values
/// ≤ 0 fall back to decimal.
fn alphabetic(v: i32, alphabet: &str) -> String {
    let letters: Vec<char> = alphabet.chars().collect();
    let mut n = match usize::try_from(v) {
        Ok(n) if n > 0 => n,
        _ => return v.to_string(),
    };
    let mut out = Vec::new();
    while n > 0 {
        n -= 1;
        out.push(letters[n % letters.len()]);
        n /= letters.len();
    }
    out.into_iter().rev().collect()
}

fn to_alpha(v: i32, upper: bool) -> String {
    let out = alphabetic(v, "abcdefghijklmnopqrstuvwxyz");
    if upper {
        out.to_ascii_uppercase()
    } else {
        out
    }
}

/// E120-M3: whether the arguments of a `counter()` (`counters` false) or
/// `counters()` function have its shape: a name, for `counters()` a string,
/// and then a counter style.
pub(crate) fn counter_args_valid(raw: &str, counters: bool) -> bool {
    let ident = |s: &str| {
        let s = s.trim();
        !s.is_empty()
            && s.chars()
                .all(|c| c.is_alphanumeric() || c == '-' || c == '_')
    };
    let style = |s: &str| ident(s) || s.trim().starts_with("symbols(");
    let string = |s: &str| matches!(s.trim().chars().next(), Some('"' | '\''));
    let parts: Vec<&str> = raw.splitn(3, ',').collect();
    match (counters, &parts[..]) {
        (false, [n]) => ident(n),
        (false, [n, s]) => ident(n) && style(s),
        (true, [n, sep]) => ident(n) && string(sep),
        (true, [n, sep, s]) => ident(n) && string(sep) && style(s),
        _ => false,
    }
}

/// Parse `counter()` args: `name` or `name, <style>`. Returns the counter name
/// and its style (default `Decimal`).
pub(crate) fn parse_counter_args(raw: &str) -> (String, CounterStyleKind) {
    let mut parts = raw.splitn(2, ',');
    let name = parts.next().unwrap_or("").trim().to_string();
    let style = parts
        .next()
        .map(CounterStyleKind::from_keyword)
        .unwrap_or(CounterStyleKind::Decimal);
    (name, style)
}

/// E108-M6: `symbols(<system>? <string>+)`, an anonymous counter style (`raw`
/// is what is in the brackets), or the one a `counter()` style argument names.
pub(crate) fn symbols_fn(raw: &str) -> Option<CounterStyleData> {
    let comps = starfish_css::parse_component_values(raw);
    let (system, rest) = match comps.split_first() {
        Some((starfish_css::Component::Keyword(k), rest)) => (k.to_ascii_lowercase(), rest),
        _ => ("symbolic".to_string(), &comps[..]),
    };
    let symbols = rest
        .iter()
        .map(|c| match c {
            starfish_css::Component::Str(s) => Some(s.clone()),
            _ => None,
        })
        .collect::<Option<Vec<String>>>()?;
    let least = if matches!(system.as_str(), "alphabetic" | "numeric") { 2 } else { 1 };
    let known = ["cyclic", "numeric", "alphabetic", "symbolic", "fixed"].contains(&system.as_str());
    (known && symbols.len() >= least).then(|| CounterStyleData {
        system: CounterSystem::from_keyword(&system),
        symbols,
        prefix: String::new(),
        suffix: Some(" ".to_string()),
    })
}

/// E108-M6: the text of `v` in the style a `counter()` / `counters()` argument
/// names: a `symbols()` one or `kind`.
pub(crate) fn format_in(v: i32, arg: Option<&str>, kind: CounterStyleKind) -> String {
    let inner = arg.map(str::trim).and_then(|a| a.strip_prefix("symbols(")?.strip_suffix(')'));
    match inner.and_then(symbols_fn) {
        Some(data) => data.format_core(v),
        None => format_counter(v, kind),
    }
}

/// Parse `counters()` args: `name, "sep"[, <style>]`. Returns the name, the
/// separator string (quotes stripped), and the style (default `Decimal`).
pub(crate) fn parse_counters_args(raw: &str) -> (String, String, CounterStyleKind) {
    let mut parts = raw.splitn(3, ',');
    let name = parts.next().unwrap_or("").trim().to_string();
    let sep = parts
        .next()
        .map(|s| strip_quotes(s.trim()))
        .unwrap_or_default();
    let style = parts
        .next()
        .map(CounterStyleKind::from_keyword)
        .unwrap_or(CounterStyleKind::Decimal);
    (name, sep, style)
}

// E42-M3: the system of a custom `@counter-style`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CounterSystem {
    Cyclic,
    Fixed,
    Symbolic,
    Alphabetic,
    Numeric,
}

impl CounterSystem {
    /// Map a `system` descriptor keyword to a system, defaulting to `Symbolic`.
    pub(crate) fn from_keyword(k: &str) -> CounterSystem {
        // shortcut: the first value of a `fixed` one is taken for 1.
        match k.split_whitespace().next().unwrap_or("").to_ascii_lowercase().as_str() {
            "cyclic" => CounterSystem::Cyclic,
            "fixed" => CounterSystem::Fixed,
            "alphabetic" => CounterSystem::Alphabetic,
            "numeric" => CounterSystem::Numeric,
            _ => CounterSystem::Symbolic,
        }
    }
}

/// A resolved custom `@counter-style`, ready for marker formatting (E42-M3).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CounterStyleData {
    pub system: CounterSystem,
    pub symbols: Vec<String>,
    pub prefix: String,
    /// `None` ⇒ use the UA default marker suffix (". ").
    pub suffix: Option<String>,
}

impl CounterStyleData {
    /// Format `value` with this custom style, wrapped in prefix + suffix. The
    /// default suffix (when unspecified) matches the built-in `decimal` marker
    /// suffix ". ". An out-of-range value falls back to decimal (per spec, the
    /// implicit `decimal` fallback).
    pub fn format_marker(&self, value: i32) -> String {
        let core = self.format_core(value);
        let suffix = self.suffix.as_deref().unwrap_or(". ");
        format!("{}{}{}", self.prefix, core, suffix)
    }

    /// The bare counter representation (no prefix/suffix).
    pub(crate) fn format_core(&self, value: i32) -> String {
        let n = self.symbols.len();
        if n == 0 {
            return value.to_string();
        }
        match self.system {
            // symbols[(value-1) mod n], 1-based; value<=0 → decimal fallback.
            CounterSystem::Cyclic => {
                if value <= 0 {
                    return value.to_string();
                }
                let idx = (value as usize - 1) % n;
                self.symbols[idx].clone()
            }
            // symbols[value-1] in range else decimal fallback.
            CounterSystem::Fixed => {
                if value >= 1 && (value as usize) <= n {
                    self.symbols[value as usize - 1].clone()
                } else {
                    value.to_string()
                }
            }
            // repeat symbols[(value-1) mod n] ceil(value/n) times.
            CounterSystem::Symbolic => {
                if value <= 0 {
                    return value.to_string();
                }
                let v = value as usize;
                let idx = (v - 1) % n;
                let count = v.div_ceil(n);
                self.symbols[idx].repeat(count)
            }
            // bijective base-n over symbols (1→s0, n→s[n-1], n+1→s0 s0).
            CounterSystem::Alphabetic => {
                if value <= 0 {
                    return value.to_string();
                }
                let mut v = value as usize;
                let mut buf: Vec<&str> = Vec::new();
                while v > 0 {
                    v -= 1;
                    buf.push(self.symbols[v % n].as_str());
                    v /= n;
                }
                buf.into_iter().rev().collect()
            }
            // positional base-n over symbols (0-based; symbols[0] is the zero
            // digit). Negative values get a leading '-'.
            CounterSystem::Numeric => {
                let neg = value < 0;
                let mut v = value.unsigned_abs() as usize;
                if v == 0 {
                    return self.symbols[0].clone();
                }
                let mut buf: Vec<&str> = Vec::new();
                while v > 0 {
                    buf.push(self.symbols[v % n].as_str());
                    v /= n;
                }
                let body: String = buf.into_iter().rev().collect();
                if neg {
                    format!("-{}", body)
                } else {
                    body
                }
            }
        }
    }
}

/// Strip a single pair of matching surrounding quotes.
fn strip_quotes(s: &str) -> String {
    let bytes = s.as_bytes();
    if bytes.len() >= 2 {
        let first = bytes[0];
        if (first == b'"' || first == b'\'') && bytes[bytes.len() - 1] == first {
            return s[1..s.len() - 1].to_string();
        }
    }
    s.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// E120-M2: a reset lasts through the following siblings and ends with
    /// the parent; a sibling's reset takes its place, a child's nests.
    #[test]
    fn reset_scope_push_pop() {
        let mut cs = CounterState::default();
        cs.enter();
        cs.apply_reset(&[("item".into(), 0)]);
        cs.apply_increment(&[("item".into(), 1)]);
        assert_eq!(cs.value("item"), 1);
        cs.apply_reset(&[("item".into(), 5)]); // a sibling
        assert_eq!(cs.stack("item"), [5]);
        cs.enter();
        cs.apply_reset(&[("item".into(), 0)]); // a child
        assert_eq!(cs.stack("item"), [5, 0]);
        cs.leave();
        assert_eq!(cs.stack("item"), [5]);
        cs.leave();
        assert_eq!(cs.value("item"), 0);
    }

    /// E120-M1: the symbol, additive and CJK styles.
    #[test]
    fn predefined_styles() {
        assert_eq!(format_counter(3, CounterStyleKind::Disc), "\u{2022}");
        assert_eq!(format_counter(1, CounterStyleKind::UpperArmenian), "Ա");
        assert_eq!(
            format_counter(1999, CounterStyleKind::UpperArmenian),
            "ՌՋՂԹ"
        );
        assert_eq!(format_counter(11, CounterStyleKind::LowerArmenian), "ժա");
        assert_eq!(format_counter(10000, CounterStyleKind::Georgian), "ჵ");
        assert_eq!(format_counter(0, CounterStyleKind::Georgian), "0");
        assert_eq!(format_counter(105, CounterStyleKind::CjkDecimal), "一〇五");
        assert_eq!(format_counter(2, CounterStyleKind::Katakana), "イ");
    }

    #[test]
    fn increment_without_reset_instantiates() {
        let mut cs = CounterState::default();
        cs.apply_increment(&[("c".into(), 5)]);
        assert_eq!(cs.value("c"), 5);
    }

    #[test]
    fn roman_and_alpha() {
        assert_eq!(format_counter(1, CounterStyleKind::LowerRoman), "i");
        assert_eq!(format_counter(4, CounterStyleKind::LowerRoman), "iv");
        assert_eq!(format_counter(9, CounterStyleKind::UpperRoman), "IX");
        assert_eq!(format_counter(1, CounterStyleKind::LowerAlpha), "a");
        assert_eq!(format_counter(27, CounterStyleKind::LowerAlpha), "aa");
        assert_eq!(format_counter(28, CounterStyleKind::UpperAlpha), "AB");
        // out of range roman → decimal.
        assert_eq!(format_counter(4000, CounterStyleKind::LowerRoman), "4000");
    }

    #[test]
    fn parse_args() {
        let (n, _) = parse_counter_args("item");
        assert_eq!(n, "item");
        let (n2, _) = parse_counter_args("item, lower-roman");
        assert_eq!(n2, "item");
        let (n3, sep, _) = parse_counters_args("item, \".\"");
        assert_eq!((n3.as_str(), sep.as_str()), ("item", "."));
    }

    // E42-M3: custom counter-style formatting systems.
    fn data(system: CounterSystem, symbols: &[&str]) -> CounterStyleData {
        CounterStyleData {
            system,
            symbols: symbols.iter().map(|s| s.to_string()).collect(),
            prefix: String::new(),
            suffix: Some(String::new()),
        }
    }

    #[test]
    fn custom_cyclic() {
        let d = data(CounterSystem::Cyclic, &["a", "b"]);
        let core: Vec<String> = (1..=4).map(|v| d.format_marker(v)).collect();
        assert_eq!(core, ["a", "b", "a", "b"]);
    }

    #[test]
    fn custom_fixed_falls_back_to_decimal() {
        let d = data(CounterSystem::Fixed, &["x", "y"]);
        assert_eq!(d.format_marker(1), "x");
        assert_eq!(d.format_marker(2), "y");
        assert_eq!(d.format_marker(3), "3");
    }

    #[test]
    fn custom_symbolic_repeats() {
        let d = data(CounterSystem::Symbolic, &["*", "†"]);
        assert_eq!(d.format_marker(1), "*");
        assert_eq!(d.format_marker(2), "†");
        assert_eq!(d.format_marker(3), "**");
        assert_eq!(d.format_marker(4), "††");
    }

    #[test]
    fn custom_alphabetic_bijective() {
        let d = data(CounterSystem::Alphabetic, &["a", "b", "c"]);
        let got: Vec<String> = (1..=5).map(|v| d.format_marker(v)).collect();
        assert_eq!(got, ["a", "b", "c", "aa", "ab"]);
    }

    #[test]
    fn custom_numeric_positional() {
        // base-3 over 0,1,2.
        let d = data(CounterSystem::Numeric, &["0", "1", "2"]);
        assert_eq!(d.format_marker(0), "0");
        assert_eq!(d.format_marker(1), "1");
        assert_eq!(d.format_marker(2), "2");
        assert_eq!(d.format_marker(3), "10");
        assert_eq!(d.format_marker(4), "11");
    }

    #[test]
    fn custom_default_suffix() {
        // suffix None → UA default ". "; prefix wraps the front.
        let d = CounterStyleData {
            system: CounterSystem::Cyclic,
            symbols: vec!["\u{25AA}".to_string()],
            prefix: ">".to_string(),
            suffix: None,
        };
        assert_eq!(d.format_marker(1), ">\u{25AA}. ");
    }
}
