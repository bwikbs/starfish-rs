//! E114-M1: the value sanitization algorithm of each `<input>` type (HTML
//! §4.10.5.1), applied where [`Document::control_value`] reads a value.
//! E114-M3: the algorithm of every type. `control_value` applies it to the
//! default value; a dirty value is stored sanitized when a script sets it
//! (`Document::set_sanitized_value`) or the type changes, and the user's
//! typing is kept as typed (a number being typed, `1e`, is no number yet).
//! E196-M1: `.value` reads that by `Document::api_value`.
// shortcut: a dirty value is not sanitized again when `multiple`, `min`,
// `max` or `step` change.

use std::borrow::Cow;

use crate::{Document, NodeId};

/// `raw` (a value of `<input>` `id`) as the sanitization algorithm of input
/// type `kind` leaves it.
pub(crate) fn sanitize<'a>(doc: &Document, id: NodeId, kind: &str, raw: &'a str) -> Cow<'a, str> {
    match kind {
        "text" | "search" | "tel" | "password" => strip_newlines(raw),
        "url" => trim_ascii(&strip_newlines(raw)).to_string().into(),
        "email" if doc.get_attribute(id, "multiple").is_some() => {
            let list: Vec<&str> = raw.split(',').map(trim_ascii).collect();
            Cow::Owned(list.join(","))
        }
        "email" => trim_ascii(&strip_newlines(raw)).to_string().into(),
        "number" => valid_or_empty(raw, parse_float(raw).is_some()),
        "range" => range(doc, id, raw),
        "color" => color(raw),
        "date" => valid_or_empty(raw, date_prefix(raw) == Some("")),
        "month" => valid_or_empty(raw, month_prefix(raw).is_some_and(|m| m.2.is_empty())),
        "week" => valid_or_empty(raw, valid_week(raw)),
        "time" => valid_or_empty(raw, parse_time(raw).is_some()),
        "datetime-local" => datetime_local(raw).map_or(Cow::Borrowed(""), Cow::Owned),
        _ => Cow::Borrowed(raw),
    }
}

fn strip_newlines(s: &str) -> Cow<'_, str> {
    if s.contains(['\n', '\r']) {
        Cow::Owned(s.replace(['\n', '\r'], ""))
    } else {
        Cow::Borrowed(s)
    }
}

fn trim_ascii(s: &str) -> &str {
    s.trim_matches(|c: char| matches!(c, '\t' | '\n' | '\x0c' | '\r' | ' '))
}

fn valid_or_empty(raw: &str, valid: bool) -> Cow<'_, str> {
    Cow::Borrowed(if valid { raw } else { "" })
}

/// A valid floating-point number (HTML §2.3.4.3), finite once parsed.
pub(crate) fn parse_float(s: &str) -> Option<f64> {
    let b = s.as_bytes();
    let digits = |mut i: usize| {
        let start = i;
        while i < b.len() && b[i].is_ascii_digit() {
            i += 1;
        }
        (i, i > start)
    };
    let mut i = usize::from(b.first() == Some(&b'-'));
    let (j, int) = digits(i);
    i = j;
    if b.get(i) == Some(&b'.') {
        let (j, frac) = digits(i + 1);
        if !frac {
            return None;
        }
        i = j;
    } else if !int {
        return None;
    }
    if matches!(b.get(i), Some(b'e' | b'E')) {
        i += 1;
        if matches!(b.get(i), Some(b'+' | b'-')) {
            i += 1;
        }
        let (j, exp) = digits(i);
        if !exp {
            return None;
        }
        i = j;
    }
    if i != b.len() {
        return None;
    }
    let n: f64 = s.parse().ok()?;
    n.is_finite().then_some(n)
}

/// `n` the way a script prints it (`String(n)`), rounded to 15 digits so
/// that stepping leaves no binary noise (`0.30000000000000004`).
// shortcut: Rust's shortest form, which is a script's for 1e-7 <= |n| < 1e21;
// outside that a script writes an exponent. Fine for range values.
fn number_string(n: f64) -> String {
    let n: f64 = format!("{n:.14e}").parse().unwrap_or(n);
    if n == 0.0 {
        return "0".into();
    }
    n.to_string()
}

/// The range state (HTML §4.10.5.1.14): the default is the middle of min
/// and max, the value is clamped to them and to the nearest allowed step.
fn range<'a>(doc: &Document, id: NodeId, raw: &'a str) -> Cow<'a, str> {
    let attr = |name| doc.get_attribute(id, name).and_then(parse_float);
    let min = attr("min").unwrap_or(0.0);
    let max = attr("max").unwrap_or(100.0).max(min);
    let parsed = parse_float(raw);
    let mut v = parsed.unwrap_or(min + (max - min) / 2.0);
    let mut changed = parsed.is_none();
    if v < min || v > max {
        v = v.clamp(min, max);
        changed = true;
    }
    let step = match doc.get_attribute(id, "step") {
        Some(s) if s.trim().eq_ignore_ascii_case("any") => None,
        Some(s) => Some(parse_float(s).filter(|&s| s > 0.0).unwrap_or(1.0)),
        None => Some(1.0),
    };
    if let Some(step) = step {
        // The step base: `min`, else the `value` attribute, else 0.
        let base = attr("min").or_else(|| attr("value")).unwrap_or(0.0);
        let at = (v - base) / step;
        if (at - at.round()).abs() > 1e-9 {
            let fits = |k: f64| {
                let n = base + k * step;
                (n >= min - 1e-9 && n <= max + 1e-9).then_some(n)
            };
            let (lo, hi) = (fits(at.floor()), fits(at.ceil()));
            let pick = match (lo, hi) {
                (Some(l), Some(h)) => Some(if v - l < h - v { l } else { h }),
                (l, h) => h.or(l),
            };
            if let Some(n) = pick {
                v = n;
                changed = true;
            }
        }
    }
    if changed {
        Cow::Owned(number_string(v))
    } else {
        Cow::Borrowed(raw)
    }
}

/// A valid simple color, lowercased; else `#000000`.
// shortcut: the simple colors only, not every CSS color (`crimson`,
// `rgb(…)`) the current spec takes; when a test list needs them.
fn color(raw: &str) -> Cow<'_, str> {
    let s = trim_ascii(raw);
    let simple =
        s.len() == 7 && s.starts_with('#') && s[1..].bytes().all(|b| b.is_ascii_hexdigit());
    if !simple {
        Cow::Borrowed("#000000")
    } else if s == raw && !s.bytes().any(|b| b.is_ascii_uppercase()) {
        Cow::Borrowed(raw)
    } else {
        Cow::Owned(s.to_ascii_lowercase())
    }
}

/// `n` ASCII digits at the start of `s` (exactly, or at least `n` with
/// `more`), as a number, and the rest.
fn number_at(s: &str, n: usize, more: bool) -> Option<(u32, &str)> {
    let len = s.bytes().take_while(u8::is_ascii_digit).count();
    if len < n || (!more && len != n) || len > 9 {
        return None;
    }
    Some((s[..len].parse().ok()?, &s[len..]))
}

fn days_in_month(year: u32, month: u32) -> u32 {
    match month {
        2 if year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400)) => {
            29
        }
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// A valid month string `YYYY-MM` (a year of 4 digits or more, above 0).
fn month_prefix(s: &str) -> Option<(u32, u32, &str)> {
    let (year, rest) = number_at(s, 4, true)?;
    let (month, rest) = number_at(rest.strip_prefix('-')?, 2, false)?;
    (year > 0 && (1..=12).contains(&month)).then_some((year, month, rest))
}

fn date_prefix(s: &str) -> Option<&str> {
    let (year, month, rest) = month_prefix(s)?;
    let (day, rest) = number_at(rest.strip_prefix('-')?, 2, false)?;
    (1..=days_in_month(year, month))
        .contains(&day)
        .then_some(rest)
}

/// Days from 1970-01-01 to a date.
fn days(year: u32, month: u32, day: u32) -> f64 {
    let y = f64::from(year) - 1.0;
    let before: u32 = (1..month).map(|m| days_in_month(year, m)).sum();
    y * 365.0 + (y / 4.0).floor() - (y / 100.0).floor() + (y / 400.0).floor() - 719_162.0 + f64::from(before + day - 1)
}

/// E196-M1: `s`, a value of input type `kind`, as a number: ms, or months since 1970.
pub fn input_number(kind: &str, s: &str) -> Option<f64> {
    const DAY: f64 = 864e5;
    let date = |s: &str| {
        date_prefix(s).filter(|rest| rest.is_empty())?;
        let (year, month, day) = month_prefix(s)?;
        Some(days(year, month, number_at(&day[1..], 2, false)?.0) * DAY)
    };
    let time = |s: &str| {
        let (h, m, sec, frac) = parse_time(s)?;
        let ms: f64 = format!("0.{frac}0").parse().ok()?;
        Some(f64::from(h * 3600 + m * 60 + sec) * 1e3 + (ms * 1e3).round())
    };
    match kind {
        "number" | "range" => parse_float(s),
        "date" => date(s),
        "month" => month_prefix(s).filter(|m| m.2.is_empty()).map(|(y, m, _)| (f64::from(y) - 1970.0) * 12.0 + f64::from(m) - 1.0),
        "week" if valid_week(s) => {
            let (year, rest) = number_at(s, 4, true)?;
            // Week 1 has 4 January; 1970-01-01 was a Thursday.
            let fourth = days(year, 1, 4);
            Some((fourth - (fourth + 3.0).rem_euclid(7.0) + 7.0 * (rest[2..].parse::<f64>().ok()? - 1.0)) * DAY)
        }
        "time" => time(s),
        "datetime-local" => {
            let (day, at) = s.split_once(['T', ' '])?;
            Some(date(day)? + time(at)?)
        }
        _ => None,
    }
}

/// A valid week string `YYYY-Www`: week 53 only in a year that has it.
fn valid_week(s: &str) -> bool {
    let Some((year, rest)) = number_at(s, 4, true) else {
        return false;
    };
    let Some((week, "")) = rest.strip_prefix("-W").and_then(|r| number_at(r, 2, false)) else {
        return false;
    };
    if year == 0 {
        return false;
    }
    // Day of the week of 1 January (0 = Monday), Gauss's formula.
    let y = year - 1;
    let jan1 = (y + y / 4 - y / 100 + y / 400) % 7;
    let leap = days_in_month(year, 2) == 29;
    let weeks = if jan1 == 3 || (leap && jan1 == 2) {
        53
    } else {
        52
    };
    (1..=weeks).contains(&week)
}

/// A valid time string `HH:MM[:SS[.s{1,3}]]`: (hours, minutes, seconds,
/// the fraction's digits).
fn parse_time(s: &str) -> Option<(u32, u32, u32, &str)> {
    let (h, rest) = number_at(s, 2, false)?;
    let (m, rest) = number_at(rest.strip_prefix(':')?, 2, false)?;
    let (mut sec, mut frac) = (0, "");
    if let Some(rest) = rest.strip_prefix(':') {
        let (n, rest) = number_at(rest, 2, false)?;
        sec = n;
        if let Some(f) = rest.strip_prefix('.') {
            if !(1..=3).contains(&f.len()) || !f.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            frac = f;
        } else if !rest.is_empty() {
            return None;
        }
    } else if !rest.is_empty() {
        return None;
    }
    (h < 24 && m < 60 && sec < 60).then_some((h, m, sec, frac))
}

/// A valid local date and time string, normalized: `T` between them and the
/// shortest time (no zero seconds, no trailing zeros in the fraction).
fn datetime_local(s: &str) -> Option<String> {
    let rest = date_prefix(s)?;
    let date = &s[..s.len() - rest.len()];
    let time = rest.strip_prefix(['T', ' '])?;
    let (h, m, sec, frac) = parse_time(time)?;
    let frac = frac.trim_end_matches('0');
    let mut out = format!("{date}T{h:02}:{m:02}");
    if sec != 0 || !frac.is_empty() {
        out.push_str(&format!(":{sec:02}"));
    }
    if !frac.is_empty() {
        out.push('.');
        out.push_str(frac);
    }
    Some(out)
}

#[cfg(test)]
mod e114_tests {
    use crate::Document;

    /// The value `.value` reads for `raw` set by a script in an `<input>` with
    /// `attrs`.
    fn value(attrs: &[(&str, &str)], raw: &str) -> String {
        let mut doc = Document::new();
        let i = doc.create_element("input");
        for (k, v) in attrs {
            doc.set_attribute(i, k, v);
        }
        doc.set_sanitized_value(i, raw);
        doc.control_value(i)
    }

    #[test]
    fn line_breaks_and_white_space() {
        let cases = [
            ("text", "0\r\n1", "01"),
            ("search", "a\nb", "ab"),
            ("tel", " 1234 ", " 1234 "),
            ("password", "\rAB\n", "AB"),
            ("url", " a\r\na ", "aa"),
            ("email", " a@b\n ", "a@b"),
            ("hidden", "a\nb", "a\nb"),
            ("bogus", "a\nb", "ab"),
        ];
        for (ty, raw, want) in cases {
            assert_eq!(value(&[("type", ty)], raw), want, "{ty} {raw:?}");
        }
        let multiple = [("type", "email"), ("multiple", "")];
        assert_eq!(value(&multiple, " a@b , c@d,,"), "a@b,c@d,,");
    }

    #[test]
    fn numbers() {
        let valid = [
            "11",
            "-11111.123",
            "1e2",
            "1E2",
            "1e+2",
            "1e-2",
            ".1",
            "-0",
            "9007199254740993",
        ];
        for raw in valid {
            assert_eq!(value(&[("type", "number")], raw), raw);
        }
        let invalid = [
            "1d+2",
            "foobar",
            "1.",
            "Infinity",
            "NaN",
            "2e308",
            "1e",
            "+1",
            "+",
            "-",
            "\t1",
            " 1",
            "1trailing junk",
            "１２３",
            "",
        ];
        for raw in invalid {
            assert_eq!(value(&[("type", "number")], raw), "", "{raw:?}");
        }
    }

    #[test]
    fn ranges() {
        let r = |attrs: &[(&str, &str)], raw| {
            let mut all = vec![("type", "range")];
            all.extend_from_slice(attrs);
            value(&all, raw)
        };
        let cases: &[(&[(&str, &str)], &str, &str)] = &[
            (&[], "", "50"),
            (&[], " 123", "50"),
            (&[], "200", "100"),
            (&[], "2.1", "2"),
            (&[], "1e1", "1e1"),
            (&[("min", "0"), ("max", "5")], "-10", "0"),
            (&[("min", "0"), ("max", "5")], "7", "5"),
            (&[("min", "2"), ("max", "6")], "", "4"),
            (&[("min", "0"), ("max", "7"), ("step", "2")], "", "4"),
            (&[("min", "0"), ("max", "7"), ("step", "2")], "7", "6"),
            (&[("min", "2"), ("max", "-3")], "", "2"),
            (&[("min", "5"), ("max", "12.6")], "6.7", "7"),
            (&[("min", "5.3"), ("max", "12")], "6.7", "6.3"),
            (
                &[("min", "5.3"), ("max", "12"), ("step", "0.5")],
                "6.7",
                "6.8",
            ),
            (&[("min", "0"), ("max", "5"), ("step", "xyz")], "ppp", "3"),
            (&[("min", "0"), ("max", "100"), ("step", "20")], "", "60"),
            (&[("min", "0"), ("max", "1"), ("step", ".1")], "0.6", "0.6"),
            (&[("step", "any")], "2.5", "2.5"),
        ];
        for (attrs, raw, want) in cases {
            assert_eq!(r(attrs, raw), *want, "{attrs:?} {raw:?}");
        }
    }

    #[test]
    fn colors() {
        let cases = [
            ("", "#000000"),
            ("#ffffff", "#ffffff"),
            ("#0F0F0F", "#0f0f0f"),
            (" #ABCDEF ", "#abcdef"),
            ("#fff", "#000000"),
            ("#gggggg", "#000000"),
            ("#ffffff;", "#000000"),
        ];
        for (raw, want) in cases {
            assert_eq!(value(&[("type", "color")], raw), want, "{raw:?}");
        }
    }

    #[test]
    fn dates_and_times() {
        let cases = [
            ("date", "2014-01-31", "2014-01-31"),
            ("date", "2014-02-29", ""),
            ("date", "2016-02-29", "2016-02-29"),
            ("date", "2014-04-31", ""),
            ("date", "0000-01-01", ""),
            ("date", "12345-01-01", "12345-01-01"),
            ("date", "2014-1-01", ""),
            ("month", "2014-12", "2014-12"),
            ("month", "2014-13", ""),
            ("week", "2014-W52", "2014-W52"),
            ("week", "2014-W53", ""),
            ("week", "2015-W53", "2015-W53"),
            ("week", "2020-W53", "2020-W53"),
            ("week", "2017-w52", ""),
            ("week", "2017-W52-", ""),
            ("time", "23:59:59.999", "23:59:59.999"),
            ("time", "24:00", ""),
            ("time", "11:1", ""),
            ("time", "11:11:12.1234", ""),
            (
                "datetime-local",
                "2014-01-01T11:11:11.111",
                "2014-01-01T11:11:11.111",
            ),
            ("datetime-local", "2014-01-01 11:11", "2014-01-01T11:11"),
            (
                "datetime-local",
                "2014-01-01 00:00:00.000",
                "2014-01-01T00:00",
            ),
            (
                "datetime-local",
                "2022-04-19T12:34:56.010",
                "2022-04-19T12:34:56.01",
            ),
            ("datetime-local", "2014-01-01H11:11", ""),
            ("datetime-local", "2014-01-01 11:11:", ""),
            ("datetime-local", "2014-01-0 11:11", ""),
        ];
        for (ty, raw, want) in cases {
            assert_eq!(value(&[("type", ty)], raw), want, "{ty} {raw:?}");
        }
    }
}
