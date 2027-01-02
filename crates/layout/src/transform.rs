//! E237-M2: the mappings of `text-transform` (CSS Text 3 §2.1).

use icu_casemap::options::{LeadingAdjustment, TitlecaseOptions, TrailingCase};
use icu_casemap::CaseMapper;
use icu_locale_core::LanguageIdentifier;
use starfish_style::TextTransform;
use unicode_properties::{GeneralCategory, GeneralCategoryGroup, UnicodeGeneralCategory};

/// `s` in the case of `tt`, by the rules of `lang`. `in_word`: it goes on with a word that
/// has its first letter already.
pub(crate) fn case(s: &str, tt: TextTransform, lang: &str, in_word: bool) -> String {
    // Those of a language are of its usual script: not of `tr-Cyrl` (CSS Text 3, appendix E).
    let lang = LanguageIdentifier::try_from_str(lang).ok();
    let usual = |l: &LanguageIdentifier| l.script.is_none_or(|s| ["Latn", "Grek", "Armn"].contains(&s.as_str()));
    let lang = lang.filter(usual).unwrap_or(LanguageIdentifier::UNKNOWN);
    let map = CaseMapper::new();
    match tt {
        TextTransform::None => s.to_string(),
        TextTransform::Uppercase => map.uppercase_to_string(s, &lang).into_owned(),
        TextTransform::Lowercase => map.lowercase_to_string(s, &lang).into_owned(),
        TextTransform::Capitalize => capitalize(s, &lang, in_word),
        TextTransform::MathAuto => {
            let mut all = s.chars();
            match (all.next(), all.next()) {
                (Some(c), None) => italic(c).to_string(),
                _ => s.to_string(),
            }
        }
    }
}

/// What a character does to the word it is in or beside.
enum Part {
    Letter,
    /// `_`, or a mark: as what is before it.
    With,
    /// Within a word only between two letters: `john's`.
    Between,
    End,
}

fn part(c: char) -> Part {
    use GeneralCategory as C;
    match c.general_category_group() {
        GeneralCategoryGroup::Letter | GeneralCategoryGroup::Number => Part::Letter,
        GeneralCategoryGroup::Mark => Part::With,
        _ if matches!(c.general_category(), C::ConnectorPunctuation | C::Format) => Part::With,
        _ if ".'’‘·:‧․﹒＇．：״".contains(c) => Part::Between,
        _ => Part::End,
    }
}

/// Whether a word with a letter goes on after `before`; `None`: what is before that tells.
pub(crate) fn ends_in_word(before: &str) -> Option<bool> {
    let mut between = 0;
    for c in before.chars().rev() {
        match part(c) {
            Part::Letter => return Some(between < 2),
            Part::With => {}
            Part::Between => between += 1,
            Part::End => return Some(false),
        }
    }
    (between > 0).then_some(false)
}

/// The first letter of each word in titlecase, the others as they are.
fn capitalize(s: &str, lang: &LanguageIdentifier, mut in_word: bool) -> String {
    let mut options = TitlecaseOptions::default();
    options.leading_adjustment = Some(LeadingAdjustment::None);
    options.trailing_case = Some(TrailingCase::Unchanged);
    let mut out = String::with_capacity(s.len());
    let (mut between, mut done) = (false, 0);
    for (i, c) in s.char_indices() {
        if i < done {
            continue;
        }
        match part(c) {
            Part::Letter if !in_word => {
                // (With what is beside it: Dutch `ij`, a Greek accent.)
                let near = s[i..].char_indices().take_while(|(_, c)| matches!(part(*c), Part::Letter | Part::With)).take(3);
                done = near.last().map_or(s.len(), |(at, c)| i + at + c.len_utf8());
                out += &CaseMapper::new().titlecase_segment_with_only_case_data_to_string(&s[i..done], lang, options);
                (in_word, between) = (true, false);
                continue;
            }
            Part::Letter => between = false,
            Part::With => {}
            Part::Between if in_word && !between => between = true,
            Part::Between | Part::End => in_word = false,
        }
        out.push(c);
    }
    out
}

/// `full-width`: the wide form of `c`, if there is one.
pub(crate) fn full_width(c: char) -> char {
    const KANA: &str = "。「」、・ヲァィゥェォャュョッーアイウエオカキクケコサシスセソタチツテトナニヌネノハヒフヘホマミムメモヤユヨラリルレロワン\u{3099}\u{309A}";
    let n = c as u32;
    let to = match n {
        0x20 => 0x3000,
        0x21..=0x7E => n + 0xFEE0,
        0x2985..=0x2986 => n - 0x2985 + 0xFF5F,
        0xFF61..=0xFF9F => return KANA.chars().nth((n - 0xFF61) as usize).unwrap_or(c),
        0xFFA0 => 0x3164,
        0xFFA1..=0xFFBE => n - 0xFFA1 + 0x3131,
        0xFFC2..=0xFFC7 => n - 0xFFC2 + 0x314F,
        0xFFCA..=0xFFCF => n - 0xFFCA + 0x3155,
        0xFFD2..=0xFFD7 => n - 0xFFD2 + 0x315B,
        0xFFDA..=0xFFDC => n - 0xFFDA + 0x3161,
        _ => return pair("¢￠£￡¬￢¯￣¦￤¥￥₩￦￨│￩←￪↑￫→￬↓￭■￮○", c),
    };
    char::from_u32(to).unwrap_or(c)
}

/// `full-size-kana`: the large form of a small kana.
pub(crate) fn full_size_kana(c: char) -> char {
    pair(
        "ぁあぃいぅうぇえぉおっつゃやゅゆょよゎわゕかゖけァアィイゥウェエォオッツャヤュユョヨヮワヵカヶケ\
         ㇰクㇱシㇲスㇳトㇴヌㇵハㇶヒㇷフㇸヘㇹホㇺムㇻラㇼリㇽルㇾレㇿロ\
         \u{1B132}こ\u{1B150}ゐ\u{1B151}ゑ\u{1B152}を\u{1B155}コ\u{1B164}ヰ\u{1B165}ヱ\u{1B166}ヲ\u{1B167}ン\
         ｧｱｨｲｩｳｪｴｫｵｬﾔｭﾕｮﾖｯﾂ",
        c,
    )
}

/// What is after `c` in `pairs`, or `c`.
fn pair(pairs: &str, c: char) -> char {
    let mut all = pairs.chars();
    while let (Some(from), Some(to)) = (all.next(), all.next()) {
        if from == c {
            return to;
        }
    }
    c
}

/// `math-auto`: `c` in mathematical italics.
fn italic(c: char) -> char {
    let n = c as u32;
    let to = match n {
        0x68 => 0x210E,
        0x41..=0x5A => n - 0x41 + 0x1D434,
        0x61..=0x7A => n - 0x61 + 0x1D44E,
        0x391..=0x3A1 | 0x3A3..=0x3A9 => n - 0x391 + 0x1D6E2,
        0x3B1..=0x3C9 => n - 0x3B1 + 0x1D6FC,
        0x131 => 0x1D6A4,
        0x237 => 0x1D6A5,
        0x3F4 => 0x1D6F3,
        0x2207 => 0x1D6FB,
        0x2202 => 0x1D715,
        0x3F5 => 0x1D716,
        0x3D1 => 0x1D717,
        0x3F0 => 0x1D718,
        0x3D5 => 0x1D719,
        0x3F1 => 0x1D71A,
        0x3D6 => 0x1D71B,
        _ => n,
    };
    char::from_u32(to).unwrap_or(c)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cases_of_languages() {
        let of = |s: &str, tt, lang: &str| case(s, tt, lang, false);
        let (upper, lower, cap) = (TextTransform::Uppercase, TextTransform::Lowercase, TextTransform::Capitalize);
        assert_eq!(of("καλημέρα αύριο ή", upper, "el"), "ΚΑΛΗΜΕΡΑ ΑΥΡΙΟ Ή");
        assert_eq!(of("ijsland bijna", cap, "nl"), "IJsland Bijna");
        assert_eq!(of("iı", upper, "tr"), "İI");
        assert_eq!(of("I", lower, "tr-Cyrl"), "i");
        assert_eq!(of("foo-bar foo_bar john's un·e", cap, ""), "Foo-Bar Foo_bar John's Un·e");
        assert_eq!(of("x", TextTransform::MathAuto, ""), "\u{1D465}");
        assert_eq!(of("xy", TextTransform::MathAuto, ""), "xy");
    }

    #[test]
    fn forms() {
        let wide = |s: &str| s.chars().map(full_width).collect::<String>();
        assert_eq!(wide("a !ｱﾝﾡ￮¢漢"), "ａ　！アンㄱ○￠漢");
        assert_eq!("ぁㇿｯあ".chars().map(full_size_kana).collect::<String>(), "あロﾂあ");
    }
}
