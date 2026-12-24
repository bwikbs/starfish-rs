// starfish: `Date.parse` as V8 does it: the ISO form first, then whatever has numbers, names
// of months, a time and a zone in it.

use boa_string::JsString;

use super::utils::{make_date, make_day, make_time, time_clip, utc_t};
use crate::context::HostHooks;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Token {
    /// Its value (of the first 9 digits that count) and how many digits it has.
    Number(i64, usize),
    Month(i64),
    /// What it adds to the hour.
    AmPm(i64),
    /// The hours from UTC.
    Zone(i64),
    Z,
    T,
    Word,
    Space,
    Symbol(char),
    /// Something of no meaning.
    Other,
    End,
}

/// The first three letters: of a longer word only for months.
const NAMES: [(&str, Token); 27] = [
    ("jan", Token::Month(1)),
    ("feb", Token::Month(2)),
    ("mar", Token::Month(3)),
    ("apr", Token::Month(4)),
    ("may", Token::Month(5)),
    ("jun", Token::Month(6)),
    ("jul", Token::Month(7)),
    ("aug", Token::Month(8)),
    ("sep", Token::Month(9)),
    ("oct", Token::Month(10)),
    ("nov", Token::Month(11)),
    ("dec", Token::Month(12)),
    ("am", Token::AmPm(0)),
    ("pm", Token::AmPm(12)),
    ("ut", Token::Zone(0)),
    ("utc", Token::Zone(0)),
    ("z", Token::Z),
    ("gmt", Token::Zone(0)),
    ("cdt", Token::Zone(-5)),
    ("cst", Token::Zone(-6)),
    ("edt", Token::Zone(-4)),
    ("est", Token::Zone(-5)),
    ("mdt", Token::Zone(-6)),
    ("mst", Token::Zone(-7)),
    ("pdt", Token::Zone(-7)),
    ("pst", Token::Zone(-8)),
    ("t", Token::T),
];

struct Scanner {
    text: Vec<char>,
    at: usize,
    next: Token,
}

impl Scanner {
    fn new(text: Vec<char>) -> Self {
        let mut scanner = Self { text, at: 0, next: Token::End };
        scanner.next = scanner.scan();
        scanner
    }

    fn take(&mut self) -> Token {
        let next = self.scan();
        std::mem::replace(&mut self.next, next)
    }

    fn skip(&mut self, symbol: char) -> bool {
        let is = self.next == Token::Symbol(symbol);
        if is {
            self.take();
        }
        is
    }

    /// The number that is next, if it has `digits` digits and lies between these.
    fn number(&mut self, digits: usize, from: i64, to: i64) -> Option<i64> {
        match self.next {
            Token::Number(n, length) if length == digits && (from..=to).contains(&n) => {
                self.take();
                Some(n)
            }
            _ => None,
        }
    }

    fn scan(&mut self) -> Token {
        let start = self.at;
        let Some(&c) = self.text.get(start) else { return Token::End };
        let run = |is: fn(&char) -> bool| self.text[start..].iter().take_while(|c| is(c)).count();
        if c.is_ascii_digit() {
            let length = run(char::is_ascii_digit);
            self.at += length;
            let digits = self.text[start..self.at].iter().filter_map(|c| c.to_digit(10));
            let digits = digits.skip_while(|&d| d == 0).take(9);
            return Token::Number(digits.fold(0, |n, d| n * 10 + i64::from(d)), length);
        }
        self.at += 1;
        if c.is_whitespace() || c == '\u{feff}' {
            return Token::Space;
        }
        if c >= 'A' {
            let length = run(|&c| c >= 'A' && !c.is_whitespace());
            self.at = start + length;
            let first = self.text[start..self.at].iter().take(3).collect::<String>().to_ascii_lowercase();
            let known = NAMES.iter().find(|(name, _)| *name == first).map(|(_, token)| *token);
            let known = known.filter(|t| length <= 3 || matches!(t, Token::Month(_)));
            return known.unwrap_or(Token::Word);
        }
        if c == '(' {
            let mut depth = 1;
            while depth > 0 && self.at < self.text.len() {
                depth += match self.text[self.at] {
                    '(' => 1,
                    ')' => -1,
                    _ => 0,
                };
                self.at += 1;
            }
            return Token::Other;
        }
        if matches!(c, ':' | '-' | '+' | '.' | ')') { Token::Symbol(c) } else { Token::Other }
    }
}

#[derive(Default)]
struct Parts {
    day: Vec<i64>,
    month: Option<i64>,
    iso: bool,
    time: Vec<i64>,
    /// `AM` or `PM`.
    half: Option<i64>,
    /// The sign, hours and minutes from UTC.
    sign: Option<i64>,
    hours: Option<i64>,
    minutes: Option<i64>,
}

fn milliseconds((n, length): (i64, usize)) -> i64 {
    match length {
        1 => n * 100,
        2 => n * 10,
        _ => n / 10_i64.pow(length.min(9) as u32 - 3),
    }
}

/// How far [`iso`] came.
enum Iso {
    Done,
    /// It is something else, and this is the token after what it read.
    Rest(Token),
    Invalid,
}

impl Parts {
    /// Is `n` the next part of a time that began?
    fn in_time(&self, n: i64) -> bool {
        match self.time.len() {
            1 | 2 => (0..60).contains(&n),
            3 => (0..1000).contains(&n),
            _ => false,
        }
    }

    fn end_time(&mut self, n: i64) {
        self.time.push(n);
        self.time.resize(4, 0);
    }

    fn zone(&mut self, hours: i64) {
        self.sign = Some(if hours < 0 { -1 } else { 1 });
        self.hours = Some(hours.abs());
        self.minutes = Some(0);
    }

    /// `YYYY-MM-DDTHH:mm:ss.sssZ`, with any number of digits after the point.
    fn iso(&mut self, s: &mut Scanner) -> Iso {
        if let Token::Symbol(sign @ ('+' | '-')) = s.next {
            let token = s.take();
            let Token::Number(n, 6) = s.next else { return Iso::Rest(token) };
            s.take();
            if (sign, n) == ('-', 0) {
                return Iso::Rest(token); // no such year
            }
            self.day.push(if sign == '-' { -n } else { n });
        } else if let Some(year) = s.number(4, 0, 9999) {
            self.day.push(year);
        } else {
            return Iso::Rest(s.take());
        }
        for last in [12, 31] {
            if !s.skip('-') {
                break;
            }
            let Some(n) = s.number(2, 1, last) else { return Iso::Rest(s.take()) };
            self.day.push(n);
        }
        if s.next == Token::T {
            s.take();
            if self.iso_time(s).is_none() || s.next != Token::End {
                return Iso::Invalid;
            }
        } else if s.next != Token::End {
            return Iso::Rest(s.take());
        } else {
            self.zone(0); // a date alone is one of UTC
        }
        self.iso = true;
        Iso::Done
    }

    fn iso_time(&mut self, s: &mut Scanner) -> Option<()> {
        let hour = s.number(2, 0, 24)?;
        let last = if hour == 24 { 0 } else { 59 };
        self.time.push(hour);
        if !s.skip(':') {
            return None;
        }
        self.time.push(s.number(2, 0, last)?);
        if s.skip(':') {
            self.time.push(s.number(2, 0, last)?);
            if s.skip('.') {
                let Token::Number(n, length) = s.take() else { return None };
                if hour == 24 && n > 0 {
                    return None;
                }
                self.time.push(milliseconds((n, length)));
            }
        }
        if s.next == Token::Z {
            s.take();
            self.zone(0);
        } else if let Token::Symbol(sign @ ('+' | '-')) = s.next {
            s.take();
            if let Some(n) = s.number(4, 0, 2359) {
                (self.hours, self.minutes) = (Some(n / 100), Some(n % 100).filter(|n| *n < 60));
                self.minutes?;
            } else {
                self.hours = Some(s.number(2, 0, 23)?);
                if !s.skip(':') {
                    return None;
                }
                self.minutes = Some(s.number(2, 0, 59)?);
            }
            self.sign = Some(if sign == '-' { -1 } else { 1 });
        }
        Some(())
    }

    /// Everything else.
    fn legacy(&mut self, s: &mut Scanner, first: Token) -> Option<()> {
        let mut number_read = !self.day.is_empty();
        let mut token = first;
        while token != Token::End {
            match token {
                Token::Number(n, _) => {
                    number_read = true;
                    if s.skip(':') {
                        if s.skip(':') {
                            if !self.time.is_empty() {
                                return None;
                            }
                            self.time.extend([n, 0]);
                        } else {
                            if self.time.len() == 4 {
                                return None;
                            }
                            self.time.push(n);
                            s.skip('.');
                        }
                    } else if s.next == Token::Symbol('.') && self.in_time(n) {
                        s.take();
                        self.time.push(n);
                        let Token::Number(n, length) = s.take() else { return None };
                        self.end_time(milliseconds((n, length)));
                    } else if self.hours.is_some() && self.minutes.is_none() && (0..60).contains(&n) {
                        self.minutes = Some(n);
                    } else if self.in_time(n) {
                        self.end_time(n);
                        let ends = matches!(
                            s.next,
                            Token::End | Token::Space | Token::Z | Token::Symbol('+' | '-')
                        );
                        if !ends {
                            return None;
                        }
                    } else {
                        if self.day.len() == 3 {
                            return None;
                        }
                        self.day.push(n);
                        s.skip('-');
                    }
                }
                Token::AmPm(add) if !self.time.is_empty() => self.half = Some(add),
                Token::Month(n) => {
                    self.month = Some(n);
                    s.skip('-');
                }
                Token::Zone(hours) if number_read => self.zone(hours),
                Token::Z if number_read => self.zone(0),
                Token::AmPm(_) | Token::Zone(_) | Token::Z | Token::T | Token::Word => {
                    if number_read || matches!(s.next, Token::Number(..)) {
                        return None;
                    }
                }
                Token::Symbol(sign @ ('+' | '-'))
                    if (self.hours, self.minutes) == (Some(0), Some(0)) || !self.time.is_empty() =>
                {
                    self.sign = Some(if sign == '-' { -1 } else { 1 });
                    let (n, length) = match s.next {
                        Token::Number(n, length) => {
                            s.take();
                            (n, length)
                        }
                        _ => (0, 0),
                    };
                    number_read = true;
                    (self.hours, self.minutes) = match length {
                        _ if s.next == Token::Symbol(':') => (Some(n), None),
                        1 | 2 => (Some(n), Some(0)),
                        3 | 4 => (Some(n / 100), Some(n % 100)),
                        _ => return None,
                    };
                }
                Token::Symbol('+' | '-' | ')') if number_read => return None,
                _ => {}
            }
            token = s.take();
        }
        Some(())
    }

    fn finish(mut self, hooks: &dyn HostHooks) -> Option<i64> {
        if self.day.is_empty() {
            return None;
        }
        self.day.resize(3, 1);
        let is_day = |n| (1..=31).contains(&n);
        let [a, b, c] = self.day[..] else { return None };
        let (mut year, month, day) = match self.month {
            None if self.iso || !is_day(a) => (a, b, c),
            None => (c, a, b),
            Some(month) if !is_day(a) => (a, month, b),
            Some(month) => (b, month, a),
        };
        if !self.iso {
            year += match year {
                0..=49 => 2000,
                50..=99 => 1900,
                _ => 0,
            };
        }
        self.time.resize(4, 0);
        let [mut hour, minute, second, ms] = self.time[..] else { return None };
        if let Some(add) = self.half {
            if !(0..=12).contains(&hour) {
                return None;
            }
            hour = hour % 12 + add;
        }
        let whole = (hour, minute, second, ms) == (24, 0, 0, 0);
        let is_time = (0..24).contains(&hour) && minute < 60 && second < 60 && ms < 1000;
        if !(1..=12).contains(&month) || !is_day(day) || !(is_time || whole) {
            return None;
        }
        let day = make_day(year as f64, (month - 1) as f64, day as f64);
        let date = make_date(day, make_time(hour as f64, minute as f64, second as f64, ms as f64));
        let date = match self.sign {
            None => utc_t(date, hooks),
            Some(sign) => {
                let minutes = self.hours.unwrap_or(0) * 60 + self.minutes.unwrap_or(0);
                date - (sign * minutes * 60_000) as f64
            }
        };
        let t = time_clip(date);
        t.is_finite().then_some(t as i64)
    }
}

/// [`Date.parse`](https://tc39.es/ecma262/#sec-date.parse).
pub(super) fn parse_date(date: &JsString, hooks: &dyn HostHooks) -> Option<i64> {
    let text = date.code_points().map(|c| c.as_char().unwrap_or(char::REPLACEMENT_CHARACTER));
    let mut scanner = Scanner::new(text.collect());
    let mut parts = Parts::default();
    match parts.iso(&mut scanner) {
        Iso::Done => {}
        Iso::Rest(token) => parts.legacy(&mut scanner, token)?,
        Iso::Invalid => return None,
    }
    parts.finish(hooks)
}
