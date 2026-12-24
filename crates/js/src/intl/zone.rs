//! Time zones, from the system's files (RFC 9636).

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

const FILES: &str = "/usr/share/zoneinfo";

struct Zone {
    /// When a type of time begins, and which.
    changes: Vec<(i64, u8)>,
    types: Vec<(i32, String)>,
    /// What holds after the last change.
    rule: Option<Rule>,
}

/// A POSIX `TZ` string: `EST5EDT,M3.2.0,M11.1.0`.
struct Rule {
    standard: (i32, String),
    summer: Option<Summer>,
}

struct Summer {
    time: (i32, String),
    /// When it begins and ends: a day of the year and seconds of wall time.
    from: (Day, i32),
    to: (Day, i32),
}

enum Day {
    /// Month, week (5 is the last), weekday.
    Month(i64, i64, i64),
    /// Day of the year from 1, never counting February 29.
    Julian(i64),
    /// Day of the year from 0.
    Nth(i64),
}

thread_local! {
    static ZONES: RefCell<HashMap<String, Rc<Zone>>> = RefCell::default();
}

/// The IANA name of the system's time zone.
pub(super) fn system() -> String {
    let named = std::env::var("TZ").ok().map(|tz| tz.trim_start_matches(':').to_string());
    let linked = || std::fs::canonicalize("/etc/localtime").ok()?.to_str()?.split_once("zoneinfo/").map(|(_, n)| n.to_string());
    let written = || std::fs::read_to_string("/etc/timezone").ok().map(|n| n.trim().to_string());
    let known = |n: &String| !n.is_empty() && zone(n).is_some();
    let name = named.filter(known).or_else(linked).filter(known).or_else(written).filter(known);
    match name.as_deref() {
        None | Some("Etc/UTC" | "Etc/GMT" | "GMT" | "Etc/UCT" | "UCT" | "Universal" | "Zulu") => "UTC".into(),
        Some(n) => n.to_string(),
    }
}

/// What `Date.prototype.toString` calls the system's time zone at `at`: its English name.
// shortcut: of the zones that have an abbreviation of their own; the others say how far they are.
pub(crate) fn local_name(at: i64) -> String {
    thread_local!(static SYSTEM: String = system());
    let (seconds, short) = SYSTEM.with(|name| offset(name, at)).unwrap_or((0, "UTC".into()));
    let known = NAMES.iter().find(|(s, east, _)| *s == short && *east == seconds);
    known.map_or_else(
        || {
            let (sign, east) = (if seconds < 0 { '-' } else { '+' }, seconds.abs() / 60);
            format!("GMT{sign}{:02}:{:02}", east / 60, east % 60)
        },
        |(_, _, name)| name.to_string(),
    )
}

const HOUR: i32 = 3600;
/// Abbreviations, seconds east, and names.
const NAMES: &[(&str, i32, &str)] = &[
    ("UTC", 0, "Coordinated Universal Time"),
    ("KST", 9 * HOUR, "Korean Standard Time"),
    ("JST", 9 * HOUR, "Japan Standard Time"),
    ("CST", 8 * HOUR, "China Standard Time"),
    ("HKT", 8 * HOUR, "Hong Kong Standard Time"),
    ("PST", 8 * HOUR, "Philippine Standard Time"),
    ("WIB", 7 * HOUR, "Western Indonesia Time"),
    ("IST", 11 * HOUR / 2, "India Standard Time"),
    ("PKT", 5 * HOUR, "Pakistan Standard Time"),
    ("MSK", 3 * HOUR, "Moscow Standard Time"),
    ("EET", 2 * HOUR, "Eastern European Standard Time"),
    ("EEST", 3 * HOUR, "Eastern European Summer Time"),
    ("SAST", 2 * HOUR, "South Africa Standard Time"),
    ("IST", 2 * HOUR, "Israel Standard Time"),
    ("IDT", 3 * HOUR, "Israel Daylight Time"),
    ("CET", HOUR, "Central European Standard Time"),
    ("CEST", 2 * HOUR, "Central European Summer Time"),
    ("GMT", 0, "Greenwich Mean Time"),
    ("BST", HOUR, "British Summer Time"),
    ("WET", 0, "Western European Standard Time"),
    ("WEST", HOUR, "Western European Summer Time"),
    ("EST", -5 * HOUR, "Eastern Standard Time"),
    ("EDT", -4 * HOUR, "Eastern Daylight Time"),
    ("CST", -6 * HOUR, "Central Standard Time"),
    ("CDT", -5 * HOUR, "Central Daylight Time"),
    ("MST", -7 * HOUR, "Mountain Standard Time"),
    ("MDT", -6 * HOUR, "Mountain Daylight Time"),
    ("PST", -8 * HOUR, "Pacific Standard Time"),
    ("PDT", -7 * HOUR, "Pacific Daylight Time"),
    ("AKST", -9 * HOUR, "Alaska Standard Time"),
    ("AKDT", -8 * HOUR, "Alaska Daylight Time"),
    ("HST", -10 * HOUR, "Hawaii-Aleutian Standard Time"),
    ("AEST", 10 * HOUR, "Australian Eastern Standard Time"),
    ("AEDT", 11 * HOUR, "Australian Eastern Daylight Time"),
    ("NZST", 12 * HOUR, "New Zealand Standard Time"),
    ("NZDT", 13 * HOUR, "New Zealand Daylight Time"),
];

/// How far east of UTC the time of zone `name` is at `at`, in seconds, and its abbreviation.
pub(super) fn offset(name: &str, at: i64) -> Option<(i32, String)> {
    let z = zone(name)?;
    let next = z.changes.partition_point(|(t, _)| *t <= at);
    if next == z.changes.len() {
        if let Some(rule) = &z.rule {
            return Some(rule.at(at));
        }
    }
    let kind = next.checked_sub(1).map_or(0, |i| z.changes[i].1);
    z.types.get(usize::from(kind)).cloned()
}

fn zone(name: &str) -> Option<Rc<Zone>> {
    if let Some(z) = ZONES.with_borrow(|all| all.get(name).cloned()) {
        return Some(z);
    }
    // The name comes from the page: only a file below the directory of zones.
    let plain = |part: &str| part.starts_with(|c: char| c.is_ascii_alphabetic()) && part.bytes().all(|b| b.is_ascii_alphanumeric() || b"_+-".contains(&b));
    if !name.split('/').all(plain) {
        return None;
    }
    let z = Rc::new(parse(&std::fs::read(format!("{FILES}/{name}")).ok()?)?);
    ZONES.with_borrow_mut(|all| all.insert(name.to_string(), z.clone()));
    Some(z)
}

fn number(bytes: &[u8], at: usize, size: usize) -> Option<i64> {
    let b = bytes.get(at..at + size)?;
    let start = if b[0] & 0x80 == 0 { 0 } else { -1 };
    Some(b.iter().fold(start, |n: i64, b| n << 8 | i64::from(*b)))
}

fn parse(file: &[u8]) -> Option<Zone> {
    // [UT flags, standard flags, leap seconds, changes, types, characters]
    let counts = |at: usize| -> Option<[usize; 6]> {
        if file.get(at..at + 4)? != b"TZif" {
            return None;
        }
        let mut out = [0; 6];
        for (i, n) in out.iter_mut().enumerate() {
            *n = usize::try_from(number(file, at + 20 + 4 * i, 4)?).ok()?;
        }
        Some(out)
    };
    // A file has the data twice, with times of 32 and of 64 bits.
    let [ut, std, leap, changes, types, chars] = counts(0)?;
    let second = 44 + changes * 5 + types * 6 + chars + leap * 8 + std + ut;
    let [ut, std, leap, changes, types, chars] = counts(second)?;
    let times = second + 44;
    let kinds = times + changes * 8;
    let infos = kinds + changes;
    let names = infos + types * 6;
    let end = names + chars + leap * 12 + std + ut;
    let text = file.get(names..names + chars)?;
    let changes = (0..changes).map(|i| Some((number(file, times + 8 * i, 8)?, *file.get(kinds + i)?)));
    let types = (0..types).map(|i| {
        let from = text.get(usize::from(*file.get(infos + 6 * i + 5)?)..)?;
        let name = from.split(|b| *b == 0).next()?;
        Some((number(file, infos + 6 * i, 4)? as i32, String::from_utf8_lossy(name).into_owned()))
    });
    let footer = std::str::from_utf8(file.get(end..)?).ok()?;
    Some(Zone { changes: changes.collect::<Option<_>>()?, types: types.collect::<Option<_>>()?, rule: Rule::parse(footer.trim()) })
}

impl Rule {
    fn parse(s: &str) -> Option<Rule> {
        let mut parts = s.split(',');
        let names = parts.next()?;
        let (standard, rest) = name(names)?;
        let (west, rest) = seconds(rest)?;
        let standard = (-west, standard);
        if rest.is_empty() {
            return Some(Rule { standard, summer: None });
        }
        let (summer, rest) = name(rest)?;
        let east = if rest.is_empty() { standard.0 + 3600 } else { -seconds(rest)?.0 };
        let mut day = || {
            let (day, time) = parts.next().map(|p| p.split_once('/').unwrap_or((p, "2")))?;
            let time = seconds(time)?.0;
            let day = if let Some(d) = day.strip_prefix('M') {
                let mut n = d.split('.').map(|n| n.parse().ok());
                Day::Month(n.next()??, n.next()??, n.next()??)
            } else if let Some(d) = day.strip_prefix('J') {
                Day::Julian(d.parse().ok()?)
            } else {
                Day::Nth(day.parse().ok()?)
            };
            Some((day, time))
        };
        let summer = Summer { time: (east, summer), from: day()?, to: day()? };
        Some(Rule { standard, summer: Some(summer) })
    }

    fn at(&self, at: i64) -> (i32, String) {
        let Some(s) = &self.summer else { return self.standard.clone() };
        let year = year_of((at + i64::from(self.standard.0)).div_euclid(86400));
        let from = s.from.0.of(year) * 86400 + i64::from(s.from.1 - self.standard.0);
        let to = s.to.0.of(year) * 86400 + i64::from(s.to.1 - s.time.0);
        let summer = if from < to { (from..to).contains(&at) } else { !(to..from).contains(&at) };
        if summer { s.time.clone() } else { self.standard.clone() }
    }
}

/// `EST` or `<+0330>`, and the rest.
fn name(s: &str) -> Option<(String, &str)> {
    if let Some(s) = s.strip_prefix('<') {
        return s.split_once('>').map(|(n, rest)| (n.to_string(), rest));
    }
    let end = s.find(|c: char| !c.is_ascii_alphabetic()).unwrap_or(s.len());
    Some((s[..end].to_string(), &s[end..]))
}

/// `[+-]hh[:mm[:ss]]` in seconds, and the rest.
fn seconds(s: &str) -> Option<(i32, &str)> {
    let end = s.find(|c: char| !(c.is_ascii_digit() || "+-:".contains(c))).unwrap_or(s.len());
    let (own, rest) = s.split_at(end);
    let (sign, digits) = own.strip_prefix('-').map_or((1, own.trim_start_matches('+')), |d| (-1, d));
    let mut total = 0;
    for (part, unit) in digits.split(':').zip([3600, 60, 1]) {
        total += part.parse::<i32>().ok().filter(|n| *n < 1000)? * unit;
    }
    Some((sign * total, rest))
}

/// Days from 1970-01-01 to the first of `month` (1 to 12) of `year`.
fn days(year: i64, month: i64) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let year_day = (153 * ((month + 9) % 12) + 2) / 5;
    y * 365 + y.div_euclid(4) - y.div_euclid(100) + y.div_euclid(400) + year_day - 719_468
}

fn year_of(day: i64) -> i64 {
    let guess = 1970 + day.div_euclid(366);
    let mut year = guess.max(1970 + (day as f64 / 365.2425) as i64 - 1);
    while days(year + 1, 1) <= day {
        year += 1;
    }
    year
}

impl Day {
    /// Days from 1970-01-01 to this day of `year`.
    fn of(&self, year: i64) -> i64 {
        match *self {
            Day::Nth(n) => days(year, 1) + n,
            Day::Julian(n) => days(year, 1) + n - 1 + i64::from(n >= 60 && days(year, 3) - days(year, 2) == 29),
            Day::Month(month, week, weekday) => {
                let first = days(year, month);
                let day = first + (weekday - (first + 4)).rem_euclid(7) + 7 * (week - 1);
                let next = if month == 12 { days(year + 1, 1) } else { days(year, month + 1) };
                if day >= next { day - 7 } else { day }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{days, year_of, Rule};

    #[test]
    fn the_rule_after_the_last_change_knows_summer_time() {
        assert_eq!((days(1970, 1), days(2000, 3), year_of(-1), year_of(days(2024, 1))), (0, 11017, 1969, 2024));
        let hours = |tz: &str, at: i64| Rule::parse(tz).unwrap().at(at).0 as f64 / 3600.0;
        let ny = "EST5EDT,M3.2.0,M11.1.0";
        // 2040-03-11 07:00 UTC and 2040-11-04 06:00 UTC.
        assert_eq!((hours(ny, 2_215_062_000 - 1), hours(ny, 2_215_062_000)), (-5.0, -4.0));
        assert_eq!((hours(ny, 2_235_621_600 - 1), hours(ny, 2_235_621_600)), (-4.0, -5.0));
        // The southern half: 2040-01-01 is in summer.
        assert_eq!(hours("AEST-10AEDT,M10.1.0,M4.1.0/3", 2_208_988_800), 11.0);
        assert_eq!(hours("<+0330>-3:30", 0), 3.5);
        assert!(Rule::parse("").is_none_or(|r| r.standard.0 == 0));
    }
}
