//! The order of text, near that of the CLDR root collation: spaces, punctuation, symbols,
//! digits, then letters by script; accents count when the letters are equal, case after that.
// shortcut: Han characters go by code point (not by Pinyin or strokes) and few letters
// have an expansion; the feature `intl` has the whole table.

use std::cell::RefCell;
use std::cmp::Ordering;
use std::collections::HashMap;
use std::rc::Rc;

pub(super) struct Rules<'a> {
    pub accents: bool,
    pub case: bool,
    pub numeric: bool,
    pub upper_first: bool,
    pub ignore_punctuation: bool,
    /// Its script comes before the others, and it can have letters of its own (`OWN`).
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

/// E172-M2: letters (in NFD) that come after another one, by language, `=` between equal ones.
/// `*`, the last: in all languages.
const OWN: &[(&str, &str)] = &[
    ("ca es", "n:n\u{303}"),
    ("cs", "c:c\u{30c} h:ch r:r\u{30c} s:s\u{30c} z:z\u{30c}"),
    ("da nb", "z:æ=a\u{308},ø=o\u{308}=œ,a\u{30a}"),
    ("et", "s:s\u{30c},z,z\u{30c} w:o\u{303},a\u{308},o\u{308},u\u{308}"),
    ("fi sv", "z:a\u{30a},a\u{308}=æ,o\u{308}=ø=œ"),
    ("fil", "n:n\u{303},ng"),
    ("hr", "c:c\u{30c},c\u{301} d:dz\u{30c},đ l:lj n:nj s:s\u{30c} z:z\u{30c}"),
    ("hu", "c:cs d:dz,dzs g:gy l:ly n:ny o:o\u{308} s:sz t:ty u:u\u{308} z:zs"),
    ("lt", "c:c\u{30c} s:s\u{30c} z:z\u{30c}"),
    ("lv", "c:c\u{30c} g:g\u{327} k:k\u{327} l:l\u{327} n:n\u{327} s:s\u{30c} z:z\u{30c}"),
    ("pl", "a:a\u{328} c:c\u{301} e:e\u{328} l:ł n:n\u{301} o:o\u{301} s:s\u{301} z:z\u{301},z\u{307}"),
    ("ro", "a:a\u{306},a\u{302} i:i\u{302} s:s\u{326} t:t\u{326}"),
    ("sk", "a:a\u{308} c:c\u{30c} h:ch o:o\u{302} s:s\u{30c} z:z\u{30c}"),
    ("sl", "c:c\u{30c},c\u{301} d:đ s:s\u{30c} z:z\u{30c}"),
    ("tr", "c:c\u{327} g:g\u{306} h:ı o:o\u{308} s:s\u{327} u:u\u{308}"),
    ("vi", "a:a\u{306},a\u{302} d:đ e:e\u{302} o:o\u{302},o\u{31b} u:u\u{31b}"),
    ("*", "i:ı г:ґ д:ђ е:є и:і,і\u{308},и\u{306} л:љ н:њ т:ћ у:у\u{306} ч:џ"),
];

/// By first character: what follows it in a letter of the language, the longest first, and
/// the primary weight of that letter.
type Own = HashMap<char, Vec<(Vec<char>, u32)>>;

fn own(language: &str) -> Rc<Own> {
    thread_local!(static KNOWN: RefCell<HashMap<String, Rc<Own>>> = RefCell::default());
    KNOWN.with_borrow_mut(|known| {
        if let Some(own) = known.get(language) {
            return own.clone();
        }
        let mut own = Own::new();
        let rules = OWN.iter().filter(|(l, _)| *l == "*" || l.split(' ').any(|l| l == language));
        for (after, letters) in rules.flat_map(|(_, r)| r.split(' ')).filter_map(|r| r.split_once(':')) {
            let after = after.chars().next().map_or(0, letter);
            let letters = letters.split(',').zip(1..).flat_map(|(l, i)| l.split('=').map(move |l| (l, i)));
            for (letter, i) in letters {
                let mut chars = letter.chars();
                let Some(first) = chars.next() else { continue };
                own.entry(first).or_default().push((chars.collect(), after + i));
            }
        }
        own.values_mut().for_each(|l| l.sort_by_key(|(rest, _)| std::cmp::Reverse(rest.len())));
        let own = Rc::new(own);
        known.insert(language.to_string(), own.clone());
        own
    })
}

/// The primary weight of a letter, with room for others behind it.
fn letter(c: char) -> u32 {
    LETTER + 8 * c as u32
}

/// Is `c` of the script of `language`, when that is not Latin?
fn of_script(c: char, language: &str) -> bool {
    match language {
        "ru" | "uk" | "bg" | "sr" => ('\u{400}'..='\u{52f}').contains(&c),
        "el" => ('\u{370}'..='\u{3ff}').contains(&c),
        "he" => ('\u{590}'..='\u{5ff}').contains(&c),
        "ar" => ('\u{600}'..='\u{6ff}').contains(&c),
        "hi" => ('\u{900}'..='\u{97f}').contains(&c),
        "bn" => ('\u{980}'..='\u{9ff}').contains(&c),
        "th" => ('\u{e00}'..='\u{e7f}').contains(&c),
        _ => false,
    }
}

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
    let own = own(rules.language);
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
                if let Some(e) = out.last_mut() {
                    e.accents = e.accents.wrapping_mul(128) + (c as u32 & 0x7f) + 1;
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
                let first = if of_script(small, rules.language) { LETTER - FIRST } else { 0 };
                let next = |(rest, _): &&(Vec<char>, u32)| {
                    let mut ahead = chars.clone();
                    rest.iter().all(|r| ahead.next().and_then(|c| c.to_lowercase().next()) == Some(*r))
                };
                if let Some((rest, primary)) = own.get(&small).and_then(|l| l.iter().find(next)) {
                    push(*primary - first, 0, form);
                    rest.iter().for_each(|_| {
                        chars.next();
                    });
                    continue;
                }
                const STROKE: u32 = 0x39; // U+0338
                let (letters, accents) = match small {
                    'ß' => ("ss", 1),
                    'æ' => ("ae", 1),
                    'œ' => ("oe", 1),
                    'ø' => ("o", STROKE),
                    'đ' => ("d", STROKE),
                    'ł' => ("l", STROKE),
                    _ => {
                        push(letter(small) - first, 0, form);
                        continue;
                    }
                };
                letters.chars().for_each(|l| push(letter(l), accents, form));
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
