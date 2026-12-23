//! The order of text, near that of the CLDR root collation: spaces, punctuation, symbols,
//! digits, then letters by script; accents count when the letters are equal, case after that.
// shortcut: Han characters go by code point (not by Pinyin or strokes) and few letters
// have an expansion; the feature `intl` has the whole table.

use std::cmp::Ordering;

pub(super) struct Rules<'a> {
    pub accents: bool,
    pub case: bool,
    pub numeric: bool,
    pub upper_first: bool,
    pub ignore_punctuation: bool,
    /// The script of `ko` and `zh` comes before the others.
    pub language: &'a str,
}

impl Default for Rules<'_> {
    fn default() -> Self {
        Rules { accents: true, case: true, numeric: false, upper_first: false, ignore_punctuation: false, language: "en" }
    }
}

const PUNCTUATION: &str = "_-,;:!?.'\"()[]{}@*/\\&#%`^+<=>|~$";

const SPACE: u32 = 1 << 24;
const MARK: u32 = 2 << 24;
const DIGIT: u32 = 3 << 24;
const FIRST: u32 = 4 << 24;
const LETTER: u32 = 5 << 24;
const HANGUL: u32 = 6 << 24;
const KANA: u32 = 7 << 24;
const HAN: u32 = 8 << 24;

/// Has `s` only characters that NFD leaves alone, or syllables that keep their order?
pub(super) fn composed(s: &str) -> bool {
    s.chars().all(|c| matches!(c, '\0'..='\x7f' | '\u{3400}'..='\u{9fff}' | '가'..='힣'))
}

/// One letter: what it is, its accents, and its case or form.
struct Element {
    primary: u32,
    accents: u32,
    form: u8,
}

fn elements(s: &str, rules: &Rules) -> Vec<Element> {
    let mut out: Vec<Element> = Vec::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        let mut push = |primary, accents, form| out.push(Element { primary, accents, form });
        let script = |own: u32, language| if rules.language == language { FIRST } else { own };
        match c {
            '0'..='9' if rules.numeric => {
                let mut run = String::from(c);
                while let Some(d) = chars.next_if(char::is_ascii_digit) {
                    run.push(d);
                }
                let run = run.trim_start_matches('0');
                push(DIGIT + 10 + run.len() as u32, 0, 0);
                run.bytes().for_each(|d| push(DIGIT + u32::from(d - b'0'), 0, 0));
            }
            '0'..='9' => push(DIGIT + (c as u32 - '0' as u32), 0, 0),
            '\u{300}'..='\u{36f}' | '\u{3099}' | '\u{309a}' => {
                let spanish = rules.language == "es" && c == '\u{303}';
                match out.last_mut() {
                    // ñ is a letter of its own.
                    Some(e) if spanish && e.primary == LETTER + 2 * 'n' as u32 => e.primary += 1,
                    Some(e) => e.accents = e.accents.wrapping_mul(128) + (c as u32 & 0x7f) + 1,
                    None => {}
                }
            }
            c if c.is_whitespace() || (c.is_ascii() && !c.is_ascii_alphanumeric()) => {
                let at = PUNCTUATION.find(c);
                if (at.is_some() || c.is_whitespace()) && !rules.ignore_punctuation {
                    push(at.map_or(SPACE + c as u32, |i| MARK + i as u32), 0, 0);
                }
            }
            c if c.is_control() => {}
            '\u{1100}'..='\u{11ff}' | '가'..='힣' => push(script(HANGUL, "ko") + c as u32, 0, 0),
            '\u{30a1}'..='\u{30f6}' => push(KANA + c as u32 - 0x60, 0, 1),
            '\u{3041}'..='\u{30ff}' => push(KANA + c as u32, 0, 0),
            '\u{3400}'..='\u{9fff}' | '\u{20000}'..='\u{3ffff}' => push(if rules.language == "ko" { FIRST } else { script(HAN, "zh") } + c as u32, 0, 0),
            c if !c.is_alphanumeric() => {
                if !rules.ignore_punctuation {
                    push(MARK + 0x100 + c as u32, 0, 0);
                }
            }
            c => {
                let small = c.to_lowercase().next().unwrap_or(c);
                let form = u8::from(small != c);
                let (letters, accents) = match small {
                    'ß' => ("ss", 1),
                    'æ' => ("ae", 1),
                    'œ' => ("oe", 1),
                    'ø' => ("o", 1),
                    'đ' => ("d", 1),
                    'ł' => ("l", 1),
                    'ı' => ("i", 1),
                    _ => {
                        push(LETTER + 2 * small as u32, 0, form);
                        continue;
                    }
                };
                letters.bytes().for_each(|l| push(LETTER + 2 * u32::from(l), accents, form));
            }
        }
    }
    out
}

pub(super) fn compare(a: &str, b: &str, rules: &Rules) -> i32 {
    let (a, b) = (elements(a, rules), elements(b, rules));
    let by = |key: fn(&Element) -> u32| a.iter().map(key).cmp(b.iter().map(key));
    let mut order = by(|e| e.primary);
    if rules.accents {
        order = order.then_with(|| by(|e| e.accents));
    }
    if rules.case {
        let forms = by(|e| e.form.into());
        order = order.then(if rules.upper_first { forms.reverse() } else { forms });
    }
    match order {
        Ordering::Less => -1,
        Ordering::Equal => 0,
        Ordering::Greater => 1,
    }
}
