//! E237-M3: the space `text-autospace` puts between ideographs and other letters or numbers,
//! and around French punctuation (CSS Text 4 §8.5).

use starfish_dom::Document;
use starfish_style::{ComputedStyle, RunForm, TextOrientation, WritingMode};
use unicode_properties::{GeneralCategory, GeneralCategoryGroup, UnicodeGeneralCategory};

use crate::boxtree::{BoxStyleRef, LayoutBox};
use crate::inline::{is_cjk, is_edge, CollectedItem};

/// What is beside such a space.
#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Ideograph,
    Letter,
    Digit,
    Other,
}

/// `None`: a mark or the like, which is as what it is on.
fn kind(c: char, by: Asks) -> Option<Kind> {
    let group = c.general_category_group();
    let ideograph = match c {
        '\u{3041}'..='\u{30FF}' => group != GeneralCategoryGroup::Punctuation && !('\u{3099}'..='\u{309C}').contains(&c),
        '\u{2E80}'..='\u{2FDF}' | '\u{3005}' | '\u{3007}' | '\u{3021}'..='\u{3029}' | '\u{3038}'..='\u{303B}' => true,
        '\u{31C0}'..='\u{31EF}' | '\u{31F0}'..='\u{31FF}' | '\u{3400}'..='\u{4DBF}' | '\u{4E00}'..='\u{9FFF}' => true,
        _ => matches!(c, '\u{F900}'..='\u{FAFF}' | '\u{20000}'..='\u{3FFFF}'),
    };
    Some(match group {
        _ if ideograph => Kind::Ideograph,
        GeneralCategoryGroup::Mark => return None,
        _ if matches!(c.general_category(), GeneralCategory::Format) => return None,
        _ if is_cjk(c) || ('\u{1100}'..='\u{115F}').contains(&c) => Kind::Other,
        GeneralCategoryGroup::Letter | GeneralCategoryGroup::Number if by.upright => Kind::Other,
        GeneralCategoryGroup::Letter => Kind::Letter,
        _ if c.general_category() == GeneralCategory::DecimalNumber => Kind::Digit,
        // As browsers do.
        _ if by.chinese && matches!(c, '!' | '#') => Kind::Letter,
        _ => Kind::Other,
    })
}

/// What `text-autospace` of a run asks for.
#[derive(Clone, Copy, Default, PartialEq)]
struct Asks {
    letters: bool,
    digits: bool,
    french: bool,
    replace: bool,
    chinese: bool,
    /// Letters stand as ideographs do, and get no space.
    upright: bool,
}

fn asks(style: &ComputedStyle, r: &BoxStyleRef, doc: &Document) -> Asks {
    let Some(value) = style.text_autospace().filter(|v| *v != "no-autospace") else { return Asks::default() };
    let lang = starfish_style::language(doc, r.node()).split('-').next().unwrap_or("");
    let is = |l: &str| lang.eq_ignore_ascii_case(l);
    let whole = matches!(value, "normal" | "auto");
    let vertical = matches!(style.writing_mode, WritingMode::VerticalRl | WritingMode::VerticalLr | WritingMode::Turned);
    let upright = vertical && (style.text_orientation == TextOrientation::Upright || style.text_combined() && !style.on_its_side());
    Asks {
        letters: whole || value.contains("alpha"),
        digits: whole || value.contains("numeric"),
        french: value.contains("punctuation") && is("fr"),
        replace: value.ends_with("replace"),
        chinese: is("zh"),
        upright,
    }
}

/// The space between `a` and `b`, in ems.
fn between((a, ka): (char, Kind), (b, kb): (char, Kind), by: Asks) -> f32 {
    let side = |k| k == Kind::Letter && by.letters || k == Kind::Digit && by.digits;
    if ka == Kind::Ideograph && side(kb) || kb == Kind::Ideograph && side(ka) {
        return 0.125;
    }
    // (About the widths of U+00A0 and U+202F.)
    let apart = |c: char| !c.is_whitespace() && !";:!?«".contains(c);
    match (a, b) {
        _ if !by.french => 0.0,
        ('«', _) if !b.is_whitespace() => 0.25,
        (_, ':' | '»') if apart(a) => 0.25,
        (_, ';' | '!' | '?') if apart(a) => 0.15,
        _ => 0.0,
    }
}

/// `items` with each word parted where it has such a space in it; the part after it says how
/// wide the space is. `marker`: that one of them is no part of the text.
pub(crate) fn part<'a>(
    items: Vec<CollectedItem>,
    marker: Option<usize>,
    atomics: &[LayoutBox],
    doc: &Document,
    style_of: &dyn Fn(&BoxStyleRef) -> &'a ComputedStyle,
) -> Vec<CollectedItem> {
    let mut runs: Vec<(BoxStyleRef, Asks)> = Vec::new();
    for i in &items {
        if let CollectedItem::Word { style_ref, .. } = i {
            if runs.last().is_none_or(|r| r.0 != *style_ref) {
                runs.push((style_ref.clone(), asks(style_of(style_ref), style_ref, doc)));
            }
        }
    }
    if runs.iter().all(|r| !r.1.letters && !r.1.digits && !r.1.french) {
        return items;
    }
    let mut run = 0;
    let mut out = Vec::with_capacity(items.len() + 8);
    let mut before: Option<(char, Kind)> = None;
    for (at, mut item) in items.into_iter().enumerate() {
        match &mut item {
            CollectedItem::Word { text, style_ref, spaces_before, space_from, .. } if marker != Some(at) => {
                while runs[run].0 != *style_ref {
                    run += 1;
                }
                let by = runs[run].1;
                let first = text.chars().next().and_then(|c| Some((c, kind(c, by)?)));
                if *spaces_before == 1 && by.replace && before.zip(first).is_some_and(|(a, b)| between(a, b, by) > 0.0) {
                    (*spaces_before, *space_from) = (0, None);
                }
                if *spaces_before > 0 {
                    before = None;
                }
                let mut cuts = vec![(0, 0.0)];
                for (i, c) in text.char_indices() {
                    let Some(k) = kind(c, by) else { continue };
                    let gap = before.map_or(0.0, |a| between(a, (c, k), by));
                    if gap > 0.0 {
                        match i {
                            0 => cuts[0].1 = gap,
                            _ => cuts.push((i, gap)),
                        }
                    }
                    before = Some((c, k));
                }
                let end = text.len();
                for (n, (from, space)) in cuts.iter().enumerate() {
                    let to = cuts.get(n + 1).map_or(end, |c| c.0);
                    let mut piece = item.clone();
                    if let CollectedItem::Word { text, spaces_before, space_from, gap, .. } = &mut piece {
                        *text = text[*from..to].to_string();
                        *gap = *space;
                        if n > 0 {
                            (*spaces_before, *space_from) = (0, None);
                        }
                    }
                    out.push(piece);
                }
                continue;
            }
            // (An edge with a width parts them.)
            CollectedItem::Atomic { atom, width, space_before: None, .. }
                if atomics[*atom].oof_on_line || is_edge(&atomics[*atom]) && *width == 0.0 => {}
            _ => before = None,
        }
        out.push(item);
    }
    out
}

/// E237-M6: `items`, those of a cursive script with the letter that is before and after them,
/// unless they are `apart` (CSS Text 3 §7.3).
// shortcut: each box is shaped on its own: letters in two of them are no ligature.
pub(crate) fn join(mut items: Vec<CollectedItem>, atomics: &[LayoutBox], apart: &dyn Fn(&BoxStyleRef, &BoxStyleRef) -> bool) -> Vec<CollectedItem> {
    let mut last: Option<usize> = None;
    for i in 0..items.len() {
        match &items[i] {
            CollectedItem::Word { text, style_ref, spaces_before: 0, .. } if !text.is_ascii() => {
                if let Some(CollectedItem::Word { text: before, style_ref: r, .. }) = last.map(|l| &items[l]) {
                    let whole = format!("{before}{text}");
                    let form = RunForm::default();
                    let (a, b) = (form.cut(&whole, 0, before.len()), form.cut(&whole, before.len(), whole.len()));
                    if (a, b) != (form, form) && (r == style_ref || !apart(r, style_ref)) {
                        for (at, side, c) in [(last, 1, a.beside[1]), (Some(i), 0, b.beside[0])] {
                            if let Some(CollectedItem::Word { form, .. }) = at.map(|at| &mut items[at]) {
                                form.beside[side] = c;
                            }
                        }
                    }
                }
                last = Some(i);
            }
            CollectedItem::Word { text, .. } => last = Some(i).filter(|_| !text.is_ascii()),
            CollectedItem::Atomic { atom, space_before: None, .. } if atomics[*atom].oof_on_line || is_edge(&atomics[*atom]) => {}
            _ => last = None,
        }
    }
    items
}

/// E237-M5: the `items` with each zero width space (`<wbr>` is one) that the
/// `word-space-transform` of its run makes a space: `Some(true)` from `to` for an ideographic
/// one. Not at the start or end of the text, nor beside a forced line break.
pub(crate) fn separate(
    items: Vec<CollectedItem>,
    atomics: &[LayoutBox],
    to: &dyn Fn(&BoxStyleRef) -> Option<bool>,
) -> Vec<CollectedItem> {
    const ZERO: char = '\u{200B}';
    let made = |i: &CollectedItem| match i {
        CollectedItem::Word { text, style_ref, .. } if text.contains(ZERO) => to(style_ref),
        _ => None,
    };
    if items.iter().all(|i| made(i).is_none()) {
        return items;
    }
    // Each by itself.
    let mut all: Vec<(CollectedItem, Option<bool>)> = Vec::with_capacity(items.len() + 8);
    for item in items {
        let made = made(&item);
        let CollectedItem::Word { text, .. } = &item else {
            all.push((item, None));
            continue;
        };
        if made.is_none() {
            all.push((item, None));
            continue;
        }
        let parts = text.split_inclusive(ZERO).flat_map(|t| match t.strip_suffix(ZERO) {
            Some(t) => [t, "\u{200B}"],
            None => [t, ""],
        });
        for (n, part) in parts.filter(|t| !t.is_empty()).enumerate() {
            let mut piece = item.clone();
            if let CollectedItem::Word { text, spaces_before, space_from, .. } = &mut piece {
                *text = part.to_string();
                if n > 0 {
                    (*spaces_before, *space_from) = (0, None);
                }
            }
            all.push((piece, made.filter(|_| part.starts_with(ZERO))));
        }
    }
    let passes = |i: &(CollectedItem, Option<bool>)| {
        i.1.is_some() || matches!(&i.0, CollectedItem::Atomic { atom, .. } if atomics[*atom].oof_on_line || is_edge(&atomics[*atom]))
    };
    // Whether there is text before and after each on its line.
    let mut text_by = vec![false; all.len()];
    let mut seen = false;
    for (i, item) in all.iter().enumerate().filter(|i| !passes(i.1) || i.1.1.is_some()) {
        match item.1 {
            Some(_) => text_by[i] = seen,
            None => seen = !matches!(item.0, CollectedItem::ForcedBreak),
        }
    }
    seen = false;
    for (i, item) in all.iter().enumerate().rev().filter(|i| !passes(i.1) || i.1.1.is_some()) {
        match item.1 {
            Some(_) => text_by[i] &= seen,
            None => seen = !matches!(item.0, CollectedItem::ForcedBreak),
        }
    }
    let mut out = Vec::with_capacity(all.len());
    let mut spaces: Option<(u16, BoxStyleRef)> = None;
    for ((mut item, made), between) in all.into_iter().zip(text_by) {
        match (&mut item, made.filter(|_| between)) {
            (CollectedItem::Word { text, .. }, Some(true)) => *text = "\u{3000}".into(),
            (CollectedItem::Word { style_ref, spaces_before, space_from, .. }, Some(false)) => {
                let from = space_from.take().unwrap_or(style_ref.clone());
                spaces.get_or_insert((0, from)).0 += *spaces_before + 1;
                continue;
            }
            _ => {}
        }
        match &mut item {
            CollectedItem::Word { spaces_before, space_from, style_ref, .. } => {
                if let Some((n, from)) = spaces.take() {
                    *spaces_before += n;
                    *space_from = Some(from).filter(|f| f != style_ref);
                }
            }
            CollectedItem::Atomic { space_before, .. } => {
                if let Some((_, from)) = spaces.take() {
                    space_before.get_or_insert(from);
                }
            }
            _ => spaces = None,
        }
        out.push(item);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spaces_by_the_kinds_of_characters() {
        let all = Asks { letters: true, digits: true, french: true, ..Asks::default() };
        let of = |a: char, b: char, by| between((a, kind(a, by).unwrap()), (b, kind(b, by).unwrap()), by);
        assert_eq!([of('国', 'A', all), of('1', 'あ', all), of('א', '国', all)], [0.125; 3]);
        assert_eq!([of('国', '。', all), of('国', 'Ａ', all), of('한', 'A', all), of('a', 'b', all)], [0.0; 4]);
        assert_eq!(of('国', '1', Asks { digits: false, ..all }), 0.0);
        assert_eq!(of('国', '1', Asks { upright: true, ..all }), 0.0);
        assert!(of('a', '?', all) > 0.0 && of('!', '?', all) == 0.0);
        assert!(kind('\u{301}', all).is_none());
    }
}
