//! E224: where a line may break between two characters with no space: the pairs of UAX #14 by
//! the Unicode classes, as CSS Text 3 §5 tailors them.

use icu_properties::props::{EastAsianWidth, LineBreak as Class};
use icu_properties::CodePointMapData;
use starfish_dom::{Document, NodeId};
use starfish_style::LineBreak;
use unicode_properties::{GeneralCategory, UnicodeGeneralCategory};

/// How strict the rules are for a text.
#[derive(Clone, Copy)]
pub(crate) struct Rules<'a> {
    pub line_break: LineBreak,
    /// `word-break: break-all`: letters and digits are as ideographs.
    pub all: bool,
    /// `keep-all`: letters stay together.
    pub keep: bool,
    /// E237-M8: `manual`: none within the words of scripts that have no spaces.
    pub manual: bool,
    /// The element the text is of.
    pub of: (&'a Document, NodeId),
}

impl Rules<'_> {
    /// Whether the text is Chinese or Japanese.
    fn cjk(&self) -> bool {
        let lang = starfish_style::language(self.of.0, self.of.1).to_ascii_lowercase();
        // (By the script, if the tag has one.)
        match lang.split('-').skip(1).find(|t| t.len() == 4 && t.is_ascii() && !t.starts_with(|c: char| c.is_ascii_digit())) {
            Some(script) => matches!(script, "jpan" | "hrkt" | "hira" | "kana" | "hani" | "hans" | "hant"),
            None => matches!(lang.split('-').next(), Some("zh" | "ja")),
        }
    }
}

fn class(c: char) -> Class {
    CodePointMapData::<Class>::new().get(c)
}

fn wide(c: char) -> bool {
    matches!(CodePointMapData::<EastAsianWidth>::new().get(c), EastAsianWidth::Fullwidth | EastAsianWidth::Wide | EastAsianWidth::Halfwidth)
}

/// Leaders, which `loose` takes apart (UAX #14 IN).
pub(crate) fn inseparable(c: char) -> bool {
    class(c) == Class::IN
}

/// The class of `c` that the rules below are for.
fn resolved(c: char, rules: &Rules) -> Class {
    match class(c) {
        // (A small kana and the like: as an ideograph, but with `strict`.)
        Class::CJ if rules.line_break == LineBreak::Strict => Class::NS,
        Class::CJ => Class::ID,
        Class::AL | Class::HL | Class::NU | Class::AI | Class::SA if rules.all => Class::ID,
        Class::AI | Class::SG | Class::XX => Class::AL,
        other => other,
    }
}

fn mark(c: Class) -> bool {
    matches!(c, Class::CM | Class::ZWJ)
}

/// What `line-break` says of a break before `c`, or after `p` (CSS Text 3 §5.3).
fn tailored(p: char, c: char, rules: &Rules) -> Option<bool> {
    let (loose, strict) = (rules.line_break == LineBreak::Loose, rules.line_break == LineBreak::Strict);
    let ideograph = |c| matches!(resolved(c, rules), Class::ID | Class::H2 | Class::H3);
    let ambiguous = |c| wide(c) || CodePointMapData::<EastAsianWidth>::new().get(c) == EastAsianWidth::Ambiguous;
    match c {
        '〜' | '゠' if rules.cjk() && !strict && ideograph(p) => Some(true),
        '\u{2010}' | '\u{2013}' if loose && ideograph(p) => Some(true),
        '々' | '〻' | 'ゝ' | 'ゞ' | 'ヽ' | 'ヾ' if loose => Some(true),
        _ if loose && inseparable(c) => Some(true),
        '・' | '：' | '；' | '･' | '‼' | '⁇' | '⁈' | '⁉' | '！' | '？' if loose && rules.cjk() => Some(true),
        _ if loose && rules.cjk() && class(c) == Class::PO && ambiguous(c) && !p.is_ascii() => Some(true),
        _ if loose && rules.cjk() && class(p) == Class::PR && ambiguous(p) && !c.is_ascii() => Some(true),
        _ => None,
    }
}

/// Whether a line may break between the texts `left` and `right`.
pub(crate) fn between(left: &str, right: &str, rules: &Rules) -> bool {
    use Class as C;
    let Some(c) = right.chars().next() else { return false };
    let mut back = left.chars().rev();
    let Some(last) = back.next() else { return false };
    // Two letters or digits, most of the time.
    if !rules.all && last.is_ascii_alphanumeric() && c.is_ascii_alphanumeric() {
        return false;
    }
    let b = resolved(c, rules);
    // (A space in a word is one of `break-spaces`.)
    match (last, c) {
        (_, '\u{200B}' | ' ') if last != ' ' => return false,
        ('\u{200B}' | ' ', _) => return true,
        ('\u{200D}', _) => return false,
        _ if mark(b) => return false,
        _ => {}
    }
    // A mark is as what it is on.
    let p = std::iter::once(last).chain(back.by_ref()).find(|&c| !mark(class(c))).unwrap_or('a');
    let a = resolved(p, rules);
    let before = back.find(|&c| !mark(class(c)));
    let category = |c: char| c.general_category();
    let letter = |c| matches!(c, C::AL | C::HL);
    let ideograph = |c| matches!(c, C::ID | C::EB | C::EM);
    let syllable = |c| matches!(c, C::JL | C::JV | C::JT | C::H2 | C::H3);
    let aksara = |c| matches!(c, C::AK | C::AS) || p == '\u{25CC}';
    if a == C::WJ || b == C::WJ || a == C::GL {
        return false;
    }
    if b == C::GL {
        return matches!(a, C::BA | C::HY | C::HH);
    }
    if rules.keep && a != C::SA && p.is_alphanumeric() && c.is_alphanumeric() {
        return false; // (E151-M11: what is around punctuation is not kept, CSS Text 3 §5.2.)
    }
    if let Some(may) = tailored(p, c, rules) {
        return may && a != C::OP;
    }
    // E140-M5: as browsers do, no line ends within `a/b`, `f(x)` or `50%` but after a hyphen.
    if p.is_ascii() && c.is_ascii() && !rules.all {
        return p == '-' && before.is_some_and(char::is_alphanumeric) && c.is_alphabetic();
    }
    match (a, b) {
        (_, C::CL | C::CP | C::EX | C::IS | C::SY) | (C::OP, _) => false,
        // Quotes: between ideographs by what they are.
        (_, C::QU) => category(c) == GeneralCategory::InitialPunctuation && wide(p),
        (C::QU, _) => category(p) == GeneralCategory::FinalPunctuation && wide(c) && before.is_some_and(wide),
        (C::B2, C::B2) => false,
        (C::CB, _) | (_, C::CB) => true,
        (_, C::BA | C::HH | C::HY | C::NS | C::IN) | (C::BB, _) => false,
        // A hyphen that begins a word, or is before a number.
        (C::HY | C::HH, b) if letter(b) => before.is_some_and(|p| !p.is_whitespace()),
        (C::HY | C::IS | C::SY, C::NU) | (C::SY, C::HL) => false,
        (a, b) if (letter(a) || a == C::NU) && (letter(b) || b == C::NU) => false,
        (C::PR, b) if ideograph(b) || syllable(b) || b == C::PR => false,
        (a, C::PO) if ideograph(a) || syllable(a) => false,
        (C::PR | C::PO, b) if letter(b) || matches!(b, C::NU | C::OP) => false,
        (a, C::PR | C::PO) if letter(a) || matches!(a, C::NU | C::CL | C::CP) => false,
        (C::JL, C::JL | C::JV | C::H2 | C::H3) | (C::JV | C::H2, C::JV | C::JT) | (C::JT | C::H3, C::JT) => false,
        (C::AP, b) if aksara(b) => false,
        (a, C::VF | C::VI) if aksara(a) => false,
        (C::VI, C::AK) => false,
        (C::IS, b) if letter(b) => false,
        (a, C::OP) if letter(a) || a == C::NU => wide(c),
        (C::CP, b) if letter(b) || b == C::NU => wide(p),
        (C::RI, C::RI) | (C::EB, C::EM) => false,
        (C::SA, C::SA) => !rules.manual && syllables(p, c),
        (a, b) if (letter(a) || a == C::SA) && (letter(b) || b == C::SA) => false,
        _ => true,
    }
}

/// E140-M5: between the characters of the scripts of South East Asia, which have no spaces.
// shortcut: after any syllable, not only after words (CSS Text 3 §5.1 allows it); use a
// dictionary when a page in such a language needs it.
fn syllables(p: char, c: char) -> bool {
    // (Vowels, tones and signs that stay with the letter before; or go before one.)
    let joins = matches!(c, '\u{E2F}'..='\u{E3A}' | '\u{E45}'..='\u{E4E}' | '\u{E5A}' | '\u{E5B}'
        | '\u{EAF}'..='\u{EBC}' | '\u{EC6}'..='\u{ECE}'
        | '\u{102B}'..='\u{103E}' | '\u{104A}' | '\u{104B}' | '\u{1056}'..='\u{1059}'
        | '\u{17B4}'..='\u{17DD}');
    let leads = matches!(p, '\u{E40}'..='\u{E44}' | '\u{EC0}'..='\u{EC4}' | '\u{1039}' | '\u{17D2}');
    !joins && !leads
}
